//! In-process router tests (tower `oneshot`), against `data/processed`.

use std::path::PathBuf;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use solver_api::server::{AppState, router};
use tower::ServiceExt;

fn instances_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/processed")
}

/// `data/processed` is gitignored; data-dependent tests skip loudly without it.
fn have_small() -> bool {
    let ok = instances_dir().join("instance.small.json").is_file();
    if !ok {
        eprintln!("SKIP: data/processed/instance.small.json missing (run the ETL)");
    }
    ok
}

async fn call(
    method: Method,
    uri: &str,
    body: Option<&str>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut req = Request::builder().method(method).uri(uri);
    if body.is_some() {
        req = req.header(header::CONTENT_TYPE, "application/json");
    }
    let req = req
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_owned())))
        .unwrap();
    let res = router(AppState::new(instances_dir()))
        .oneshot(req)
        .await
        .unwrap();
    let (parts, body) = res.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes().to_vec();
    (parts.status, parts.headers, bytes)
}

fn js(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap_or_else(|e| {
        panic!(
            "non-JSON body ({e}): {}",
            String::from_utf8_lossy(&bytes[..bytes.len().min(300)])
        )
    })
}

fn assert_error(status: StatusCode, body: &[u8], want_status: StatusCode, want_code: &str) {
    let v = js(body);
    assert_eq!(status, want_status, "{v}");
    assert_eq!(v["error"]["code"], want_code, "{v}");
    assert!(
        v["error"]["message"]
            .as_str()
            .is_some_and(|m| !m.is_empty()),
        "{v}"
    );
    assert_eq!(v.as_object().unwrap().len(), 1);
}

#[tokio::test]
async fn healthz_with_and_without_api_prefix() {
    for uri in ["/healthz", "/api/healthz"] {
        let (status, headers, body) = call(Method::GET, uri, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(js(&body), json!({"status": "ok"}));
        assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
    }
}

#[tokio::test]
async fn cors_preflight() {
    let (status, headers, _) = call(Method::OPTIONS, "/api/plan", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
    assert!(
        headers[header::ACCESS_CONTROL_ALLOW_METHODS]
            .to_str()
            .unwrap()
            .contains("POST")
    );
    assert_eq!(
        headers[header::ACCESS_CONTROL_ALLOW_HEADERS],
        "content-type"
    );
}

#[tokio::test]
async fn unknown_route_and_method_are_structured() {
    let (status, _, body) = call(Method::GET, "/nope", None).await;
    assert_error(status, &body, StatusCode::NOT_FOUND, "not_found");
    let (status, _, body) = call(Method::GET, "/plan", None).await;
    assert_error(
        status,
        &body,
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
    );
}

#[tokio::test]
async fn instances_list_and_fetch() {
    if !have_small() {
        return;
    }
    for uri in ["/instances", "/api/instances"] {
        let (status, _, body) = call(Method::GET, uri, None).await;
        assert_eq!(status, StatusCode::OK);
        let names = js(&body);
        let names = names.as_array().expect("array of refs");
        assert!(names.contains(&json!("instance.small")), "{names:?}");
        assert!(
            names
                .iter()
                .all(|n| n.as_str().is_some_and(|s| s.starts_with("instance")))
        );
    }
    for uri in [
        "/instances/instance.small",
        "/api/instances/instance.small.json",
    ] {
        let (status, headers, body) = call(Method::GET, uri, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "application/json");
        let inst = js(&body);
        assert_eq!(inst["schema"], 1);
        assert!(inst["base_points"].is_array());
    }
}

#[tokio::test]
async fn unknown_ref_is_404() {
    let (status, _, body) = call(Method::GET, "/instances/does-not-exist", None).await;
    assert_error(status, &body, StatusCode::NOT_FOUND, "instance_not_found");
    let req = json!({"schema": 1, "instance_ref": "does-not-exist", "p_max": 5}).to_string();
    let (status, _, body) = call(Method::POST, "/plan", Some(&req)).await;
    assert_error(status, &body, StatusCode::NOT_FOUND, "instance_not_found");
}

#[tokio::test]
async fn path_traversal_refs_rejected() {
    for uri in [
        "/instances/..%2F..%2FCargo.toml",
        "/instances/%2Fetc%2Fpasswd",
        "/instances/..",
        "/instances/.hidden",
        "/instances/a%5Cb",
    ] {
        let (status, _, body) = call(Method::GET, uri, None).await;
        assert_error(status, &body, StatusCode::NOT_FOUND, "instance_not_found");
    }
    for iref in ["../../pyproject", "/etc/passwd", "..", "a/b"] {
        let req = json!({"schema": 1, "instance_ref": iref, "p_max": 5}).to_string();
        let (status, _, body) = call(Method::POST, "/plan", Some(&req)).await;
        assert_error(status, &body, StatusCode::NOT_FOUND, "instance_not_found");
    }
}

#[tokio::test]
async fn malformed_and_invalid_bodies() {
    for uri in ["/plan", "/rebalance", "/api/plan"] {
        let (status, _, body) = call(Method::POST, uri, Some("{not json")).await;
        assert_error(status, &body, StatusCode::BAD_REQUEST, "malformed_json");
        let (status, _, body) = call(Method::POST, uri, Some("")).await;
        assert_error(status, &body, StatusCode::BAD_REQUEST, "malformed_json");
    }
    // Well-formed JSON violating the contract (missing p_max / unknown field).
    let (status, _, body) = call(Method::POST, "/plan", Some(r#"{"schema":1}"#)).await;
    assert_error(
        status,
        &body,
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid_request",
    );
    let (status, _, body) = call(
        Method::POST,
        "/plan",
        Some(r#"{"schema":1,"p_max":3,"bogus":true}"#),
    )
    .await;
    assert_error(
        status,
        &body,
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid_request",
    );
    // Neither instance nor instance_ref.
    let (status, _, body) = call(Method::POST, "/plan", Some(r#"{"schema":1,"p_max":3}"#)).await;
    assert_error(
        status,
        &body,
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid_request",
    );
}

fn assert_plan_contract(v: &Value, p_max: u64) {
    assert_eq!(v["schema"], 1);
    let rec = v["recommended_p"].as_u64().expect("recommended_p");
    assert!((1..=p_max).contains(&rec), "{rec}");
    assert!(v["recommendation_basis"].is_string());
    assert!(v["elbow_p"].is_u64());
    assert!(v["summary_banner"].is_string());
    let curve = v["sizing_curve"].as_array().expect("sizing_curve");
    assert!(!curve.is_empty());
    for pt in curve {
        assert!(pt["p"].as_u64().is_some_and(|p| p <= p_max));
        for k in [
            "pct_risk_covered",
            "marginal_risk_gain_pct",
            "mean_response_time_min",
            "worst_region_coverage_pct",
        ] {
            assert!(pt[k].is_number(), "{k}");
        }
        assert!(pt["equity_floors_met"].is_boolean() && pt["sla_met"].is_boolean());
    }
    assert!(curve.iter().any(|pt| pt["p"].as_u64() == Some(rec)));
    let alloc = &v["recommended_allocation"];
    assert_eq!(alloc["p"].as_u64(), Some(rec));
    let assignments = alloc["assignments"].as_array().expect("assignments");
    assert!(assignments.len() as u64 <= rec);
    for a in assignments {
        assert!(a["unit_id"].is_string() && a["unit_type"].is_string() && a["pb_id"].is_u64());
    }
    assert!(alloc["per_region"].is_array());
    assert!(v["meta"]["algo"].is_string());
    assert!(v["meta"]["seed"].is_i64() && v["meta"]["elapsed_ms"].is_u64());
}

#[tokio::test]
async fn plan_by_ref() {
    if !have_small() {
        return;
    }
    for (uri, iref) in [
        ("/plan", "instance.small"),
        ("/api/plan", "instance.small.json"),
    ] {
        let req = json!({
            "schema": 1, "instance_ref": iref, "p_max": 8,
            "solver": {"seed": 1, "budget_ms": 20}
        })
        .to_string();
        let (status, _, body) = call(Method::POST, uri, Some(&req)).await;
        if status == StatusCode::OK {
            assert_plan_contract(&js(&body), 8);
        } else {
            // Core entry point still a stub.
            assert_error(
                status,
                &body,
                StatusCode::NOT_IMPLEMENTED,
                "not_implemented",
            );
        }
    }
}

#[tokio::test]
async fn plan_with_inline_instance() {
    if !have_small() {
        return;
    }
    let raw = std::fs::read_to_string(instances_dir().join("instance.small.json")).unwrap();
    // Inline wins: the bogus ref must not be consulted.
    let req = format!(
        r#"{{"schema":1,"instance_ref":"does-not-exist","instance":{raw},"p_max":6,"solver":{{"seed":1,"budget_ms":20}}}}"#
    );
    let (status, _, body) = call(Method::POST, "/plan", Some(&req)).await;
    if status == StatusCode::OK {
        assert_plan_contract(&js(&body), 6);
    } else {
        assert_error(
            status,
            &body,
            StatusCode::NOT_IMPLEMENTED,
            "not_implemented",
        );
    }
}

#[tokio::test]
async fn rebalance_by_ref_is_structured() {
    if !have_small() {
        return;
    }
    let inst: Value = serde_json::from_slice(
        &std::fs::read(instances_dir().join("instance.small.json")).unwrap(),
    )
    .unwrap();
    let pb = inst["base_points"][0]["pb_id"].clone();
    let unit_type = inst["unit_catalog"][0]["unit_type"].clone();
    let req = json!({
        "schema": 1, "instance_ref": "instance.small",
        "units": [{"unit_id": "U-1", "unit_type": unit_type, "state": "Available", "current_pb_id": pb}],
        "solver": {"seed": 1, "budget_ms": 15}
    })
    .to_string();
    let (status, _, body) = call(Method::POST, "/rebalance", Some(&req)).await;
    let v = js(&body);
    if status == StatusCode::OK {
        assert_eq!(v["schema"], 1);
        assert!(v["rebalance_triggered"].is_boolean());
        assert!(v["relocations"].is_array());
        assert!(v["metrics"]["units_moved"].is_u64());
    } else {
        // Stub (501) or a doctrine/validation verdict (422): must be the structured envelope.
        assert!(
            status == StatusCode::NOT_IMPLEMENTED || status == StatusCode::UNPROCESSABLE_ENTITY,
            "{status} {v}"
        );
        assert!(
            v["error"]["code"].is_string() && v["error"]["message"].is_string(),
            "{v}"
        );
    }
}

#[tokio::test]
async fn time_window_errors_are_structured_422() {
    if !have_small() {
        return;
    }
    // Legacy instance (no catalog): any time-window parameter is rejected.
    for (path, extra) in [
        ("/plan", json!({"p_max": 4, "time_window": "evening_rush"})),
        ("/api/plan", json!({"p_max": 4, "hour_of_day": 18})),
    ] {
        let mut body = json!({"schema": 1, "instance_ref": "instance.small"});
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let (status, _, bytes) = call(Method::POST, path, Some(&body.to_string())).await;
        assert_error(
            status,
            &bytes,
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_time_window",
        );
    }

    // Inline instance with a catalog: unknown id, conflicting pair, then success.
    let (_, _, raw) = call(Method::GET, "/instances/instance.small", None).await;
    let mut instance = js(&raw);
    instance["time_windows"] = json!([
        {"id": "evening_rush", "label": "Evening Rush (17:00-22:00)", "start_hour": 17,
         "end_hour": 22, "day_type": "all", "car_travel_multiplier": 1.55,
         "moto_travel_multiplier": 1.2}
    ]);
    let post = |extra: Value| {
        let mut body = json!({"schema": 1, "instance": instance, "p_max": 4,
                              "solver": {"seed": 1, "budget_ms": 20}});
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        body.to_string()
    };
    let (status, _, bytes) = call(
        Method::POST,
        "/plan",
        Some(&post(json!({"time_window": "ghost"}))),
    )
    .await;
    assert_error(
        status,
        &bytes,
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid_time_window",
    );
    let (status, _, bytes) = call(
        Method::POST,
        "/plan",
        Some(&post(
            json!({"time_window": "evening_rush", "hour_of_day": 3}),
        )),
    )
    .await;
    assert_error(
        status,
        &bytes,
        StatusCode::UNPROCESSABLE_ENTITY,
        "conflicting_time_window",
    );
    let (status, _, bytes) = call(
        Method::POST,
        "/plan",
        Some(&post(json!({"hour_of_day": 18}))),
    )
    .await;
    let v = js(&bytes);
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["meta"]["time_window"], "evening_rush");
    let (status, _, bytes) = call(Method::POST, "/plan", Some(&post(json!({})))).await;
    let v = js(&bytes);
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["meta"]["time_window"], Value::Null);
}
