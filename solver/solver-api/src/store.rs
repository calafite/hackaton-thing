//! Instance artefact lookup by ref inside one directory, with an in-memory
//! cache invalidated by file mtime (the ETL rewrites artefacts in place).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

use solver_core::Instance;

use crate::error::ApiError;

#[derive(Debug)]
pub struct InstanceStore {
    dir: PathBuf,
    cache: RwLock<HashMap<String, (SystemTime, Arc<Instance>)>>,
}

/// Normalises a ref to a file stem: an optional trailing `.json` is dropped;
/// only `[A-Za-z0-9._-]` is allowed, and no `..` or leading dot.
pub fn sanitize_ref(raw: &str) -> Result<&str, ApiError> {
    let stem = raw.strip_suffix(".json").unwrap_or(raw);
    let ok = !stem.is_empty()
        && stem.len() <= 128
        && !stem.starts_with('.')
        && !stem.contains("..")
        && stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if ok {
        Ok(stem)
    } else {
        Err(ApiError::instance_not_found(format!(
            "invalid instance ref {raw:?}: only [A-Za-z0-9._-] allowed"
        )))
    }
}

pub fn load_instance_file(path: &Path) -> Result<Instance, ApiError> {
    let bytes = std::fs::read(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ApiError::instance_not_found(format!("instance file {} not found", path.display()))
        } else {
            ApiError::internal(format!("reading {}: {e}", path.display()))
        }
    })?;
    serde_json::from_slice(&bytes).map_err(|e| {
        ApiError::new(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_instance",
            format!("{}: {e}", path.display()),
        )
    })
}

impl InstanceStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            cache: RwLock::new(HashMap::new()),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path_for(&self, raw: &str) -> Result<(String, PathBuf), ApiError> {
        let stem = sanitize_ref(raw)?;
        Ok((stem.to_owned(), self.dir.join(format!("{stem}.json"))))
    }

    /// Sorted stems of `instance*.json` files in the directory.
    pub fn list(&self) -> Result<Vec<String>, ApiError> {
        let rd = std::fs::read_dir(&self.dir).map_err(|e| {
            ApiError::internal(format!(
                "cannot read instances dir {}: {e}",
                self.dir.display()
            ))
        })?;
        let mut names: Vec<String> = rd
            .filter_map(|ent| ent.ok())
            .filter_map(|ent| ent.file_name().into_string().ok())
            .filter_map(|n| {
                let stem = n.strip_suffix(".json")?;
                (stem.starts_with("instance") && sanitize_ref(stem).is_ok())
                    .then(|| stem.to_owned())
            })
            .collect();
        names.sort();
        Ok(names)
    }

    pub fn read_raw(&self, raw: &str) -> Result<Vec<u8>, ApiError> {
        let (stem, path) = self.path_for(raw)?;
        std::fs::read(&path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                ApiError::instance_not_found(format!("instance {stem:?} not found"))
            } else {
                ApiError::internal(format!("reading {}: {e}", path.display()))
            }
        })
    }

    /// Blocking (file read + JSON parse on a cache miss); call off the async runtime.
    pub fn get(&self, raw: &str) -> Result<Arc<Instance>, ApiError> {
        let (stem, path) = self.path_for(raw)?;
        let mtime = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    ApiError::instance_not_found(format!("instance {stem:?} not found"))
                } else {
                    ApiError::internal(format!("stat {}: {e}", path.display()))
                }
            })?;
        if let Some((cached_mtime, inst)) = self
            .cache
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .get(&stem)
            && *cached_mtime == mtime
        {
            return Ok(inst.clone());
        }
        let inst = Arc::new(load_instance_file(&path)?);
        tracing::info!(instance = %stem, path = %path.display(), "instance loaded");
        self.cache
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(stem, (mtime, inst.clone()));
        Ok(inst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_accepts_stems_and_json_suffix() {
        assert_eq!(sanitize_ref("instance.small").unwrap(), "instance.small");
        assert_eq!(
            sanitize_ref("instance.small.json").unwrap(),
            "instance.small"
        );
        assert_eq!(sanitize_ref("sp-night_v1").unwrap(), "sp-night_v1");
    }

    #[test]
    fn sanitize_rejects_traversal() {
        for bad in [
            "",
            "..",
            "../etc/passwd",
            "a/b",
            "a\\b",
            ".hidden",
            "a..b",
            "a b",
            "/abs",
            "a%2Fb",
            ".json",
        ] {
            let e = sanitize_ref(bad).unwrap_err();
            assert_eq!(e.code, "instance_not_found", "{bad}");
        }
    }
}
