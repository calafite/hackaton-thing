//! `Problem`: the validated, densely indexed, immutable view of an `Instance`
//! under a given `PresetParams`. All algorithm code works on indices
//! (`cell`, `pb`, `region`, unit-type `t`) in instance order, never on ids.

use std::collections::{HashMap, HashSet};

use crate::error::SolveError;
use crate::model::{Instance, PresetParams, SCHEMA_VERSION, ZoneTier};

/// Response-time cap (minutes) for cells no available unit reaches (specs/02 §4.3).
pub const T_PEN: f64 = 15.0;

/// The unit type whose travel time is `moto_minutes`; every other type uses `car_minutes`.
pub const MOTO_UNIT_TYPE: &str = "MotoPatrol";

/// One non-zero coverage edge from a `(unit type, base point)` to a cell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoverageEdge {
    pub cell: u32,
    /// `p_ij,t` in `(0, 1)`.
    pub p: f64,
    /// `1 - p`, in `(0, 1)`: the factor multiplied into `uncovered[cell]`.
    pub q: f64,
    /// Travel minutes for this unit type, `<= t_cutoff_min`.
    pub t: f64,
}

/// Directed base-point-to-base-point travel link.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PbLink {
    pub to: u32,
    pub car_minutes: f64,
    pub moto_minutes: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UnitTypeInfo {
    pub name: String,
    pub unit_cost: f64,
    pub p_max: f64,
    pub tau_sla_min: f64,
    pub kappa: f64,
    pub t_cutoff_min: f64,
    /// Indexed by `ZoneTier::index()`.
    pub allowed_tiers: [bool; ZoneTier::COUNT],
    pub high_risk_min_paired: Option<u32>,
    /// Fleet count declared by the instance (`None` = not declared).
    pub available_units: Option<u32>,
    pub uses_moto_time: bool,
}

impl UnitTypeInfo {
    pub fn allows_tier(&self, tier: ZoneTier) -> bool {
        self.allowed_tiers[tier.index()]
    }
}

#[derive(Debug, Clone)]
pub struct Problem {
    pub params: PresetParams,
    pub instance_id: String,
    /// Non-fatal data defects tolerated during build; the caller should log them.
    pub warnings: Vec<String>,

    /// Catalog order; index `t`.
    pub unit_types: Vec<UnitTypeInfo>,

    // Cells, instance order.
    pub cell_ids: Vec<u32>,
    /// Composite demand `D_i >= 0`.
    pub demand: Vec<f64>,
    pub cell_region: Vec<u32>,
    pub cell_tier: Vec<ZoneTier>,
    /// `sum_i D_i`, strictly positive.
    pub total_demand: f64,

    // Base points, instance order.
    pub pb_ids: Vec<u32>,
    /// `None` when the PB's `region_id` is not listed in `regions` (no region cap applies).
    pub pb_region: Vec<Option<u32>>,
    pub pb_tier: Vec<ZoneTier>,
    pub pb_is_perimeter: Vec<bool>,
    pub pb_max_units: Vec<u32>,
    pub pb_min_paired: Vec<u32>,
    /// Unit-type indices placeable at each PB, ascending. Units must never be
    /// placed at a PB whose list excludes their type.
    pub pb_allowed_types: Vec<Vec<usize>>,

    // Regions, instance order.
    pub region_ids: Vec<String>,
    pub region_names: Vec<String>,
    /// `f_r` in `[0, 1]`.
    pub region_floor: Vec<f64>,
    pub region_max_response_min: Vec<f64>,
    pub region_max_units: Vec<u32>,
    /// `D_r`; may be 0 for a region without demand (skip it in equity terms).
    pub region_demand: Vec<f64>,
    pub region_cells: Vec<Vec<u32>>,
    pub region_pbs: Vec<Vec<u32>>,

    // CSR over (t, pb): edges of list `t * n_pbs + pb` are
    // `cov_edges[cov_offsets[k]..cov_offsets[k + 1]]`, ascending by cell.
    cov_offsets: Vec<usize>,
    cov_edges: Vec<CoverageEdge>,
    // CSR over pb, ascending by `to`.
    link_offsets: Vec<usize>,
    links: Vec<PbLink>,
    // `pb * n_types + t`.
    allowed: Vec<bool>,
    min_group: Vec<u32>,

    cell_index: HashMap<u32, usize>,
    pb_index: HashMap<u32, usize>,
    region_index: HashMap<String, usize>,
    unit_type_index: HashMap<String, usize>,
}

fn invalid(msg: String) -> SolveError {
    SolveError::InvalidInstance(msg)
}

fn check_range(what: &str, v: f64, lo: f64, hi: f64) -> Result<(), SolveError> {
    if v.is_finite() && v >= lo && v <= hi {
        Ok(())
    } else if hi.is_finite() {
        Err(invalid(format!("{what} must be in [{lo}, {hi}], got {v}")))
    } else {
        Err(invalid(format!(
            "{what} must be finite and >= {lo}, got {v}"
        )))
    }
}

impl Problem {
    /// Validates `instance` (returning `invalid_instance` on any contract or
    /// referential-integrity violation) and precomputes demand and coverage.
    pub fn build(instance: &Instance, params: &PresetParams) -> Result<Problem, SolveError> {
        params.validate()?;
        if instance.schema != SCHEMA_VERSION {
            return Err(invalid(format!(
                "unsupported schema version {}, expected {SCHEMA_VERSION}",
                instance.schema
            )));
        }
        for (name, len) in [
            ("unit_catalog", instance.unit_catalog.len()),
            ("regions", instance.regions.len()),
            ("microzones", instance.microzones.len()),
            ("base_points", instance.base_points.len()),
        ] {
            if len == 0 {
                return Err(invalid(format!("{name} must not be empty")));
            }
            if u32::try_from(len).is_err() {
                return Err(invalid(format!("{name} has too many entries ({len})")));
            }
        }
        let eps_base = instance.metadata.demand_epsilon_base;
        check_range("metadata.demand_epsilon_base", eps_base, 0.0, f64::INFINITY)?;
        let mut warnings = Vec::new();

        let mut unit_type_index = HashMap::new();
        let mut unit_types = Vec::with_capacity(instance.unit_catalog.len());
        for (t, u) in instance.unit_catalog.iter().enumerate() {
            let ctx = format!("unit_catalog['{}']", u.unit_type);
            if unit_type_index.insert(u.unit_type.clone(), t).is_some() {
                return Err(invalid(format!("duplicate unit_type '{}'", u.unit_type)));
            }
            check_range(&format!("{ctx}.unit_cost"), u.unit_cost, 0.0, f64::INFINITY)?;
            // p_max < 1 keeps q = 1 - p > 0, which incremental evaluators divide by.
            if !(u.p_max >= 0.0 && u.p_max < 1.0) {
                return Err(invalid(format!(
                    "{ctx}.p_max must be in [0, 1), got {}",
                    u.p_max
                )));
            }
            check_range(
                &format!("{ctx}.tau_sla_min"),
                u.tau_sla_min,
                0.0,
                f64::INFINITY,
            )?;
            check_range(&format!("{ctx}.kappa"), u.kappa, 0.0, f64::INFINITY)?;
            check_range(
                &format!("{ctx}.t_cutoff_min"),
                u.t_cutoff_min,
                0.0,
                f64::INFINITY,
            )?;
            if u.high_risk_min_paired == Some(0) {
                return Err(invalid(format!(
                    "{ctx}.high_risk_min_paired must be >= 1 or null"
                )));
            }
            let mut allowed_tiers = [false; ZoneTier::COUNT];
            for tier in &u.allowed_zone_tiers {
                allowed_tiers[tier.index()] = true;
            }
            unit_types.push(UnitTypeInfo {
                name: u.unit_type.clone(),
                unit_cost: u.unit_cost,
                p_max: u.p_max,
                tau_sla_min: u.tau_sla_min,
                kappa: u.kappa,
                t_cutoff_min: u.t_cutoff_min,
                allowed_tiers,
                high_risk_min_paired: u.high_risk_min_paired,
                available_units: u.available_units,
                uses_moto_time: u.unit_type == MOTO_UNIT_TYPE,
            });
        }
        let n_types = unit_types.len();

        let mut region_index = HashMap::new();
        for (r, region) in instance.regions.iter().enumerate() {
            let ctx = format!("region '{}'", region.region_id);
            if region_index.insert(region.region_id.clone(), r).is_some() {
                return Err(invalid(format!(
                    "duplicate region_id '{}'",
                    region.region_id
                )));
            }
            check_range(
                &format!("{ctx} coverage_floor"),
                region.coverage_floor,
                0.0,
                1.0,
            )?;
            check_range(
                &format!("{ctx} max_response_min"),
                region.max_response_min,
                0.0,
                f64::INFINITY,
            )?;
            if region.max_units == 0 {
                return Err(invalid(format!("{ctx} max_units must be >= 1")));
            }
            if let Some(v) = region.pop_age_index {
                check_range(&format!("{ctx} pop_age_index"), v, 0.0, 1.0)?;
            }
        }
        let n_regions = instance.regions.len();

        let n_cells = instance.microzones.len();
        let mut cell_index = HashMap::with_capacity(n_cells);
        let mut demand = Vec::with_capacity(n_cells);
        let mut cell_region = Vec::with_capacity(n_cells);
        let mut region_demand = vec![0.0; n_regions];
        let mut region_cells = vec![Vec::new(); n_regions];
        for (i, cell) in instance.microzones.iter().enumerate() {
            let ctx = format!("microzone cell_id={}", cell.cell_id);
            if cell_index.insert(cell.cell_id, i).is_some() {
                return Err(invalid(format!("duplicate cell_id {}", cell.cell_id)));
            }
            let &r = region_index.get(&cell.region_id).ok_or_else(|| {
                invalid(format!(
                    "{ctx} references unknown region_id '{}'",
                    cell.region_id
                ))
            })?;
            check_range(
                &format!("{ctx} weighted_crimes"),
                cell.weighted_crimes,
                0.0,
                f64::INFINITY,
            )?;
            check_range(
                &format!("{ctx} pop_density_norm"),
                cell.pop_density_norm,
                0.0,
                1.0,
            )?;
            check_range(
                &format!("{ctx} circulation_poi_norm"),
                cell.circulation_poi_norm,
                0.0,
                1.0,
            )?;
            check_range(
                &format!("{ctx} vulnerability_norm"),
                cell.vulnerability_norm,
                0.0,
                1.0,
            )?;
            if let Some(v) = cell.pop_age_norm {
                check_range(&format!("{ctx} pop_age_norm"), v, 0.0, 1.0)?;
            }
            // specs/02 §3: age falls back cell -> parent region -> density only.
            let age = cell.pop_age_norm.or(instance.regions[r].pop_age_index);
            let demog = match age {
                Some(age) => params.alpha_dens * cell.pop_density_norm + params.alpha_age * age,
                None => cell.pop_density_norm,
            };
            let d = cell.weighted_crimes.ln_1p()
                * (params.w1 * demog
                    + params.w2 * cell.circulation_poi_norm
                    + params.w3 * cell.vulnerability_norm
                    + eps_base);
            demand.push(d);
            cell_region.push(r as u32);
            region_demand[r] += d;
            region_cells[r].push(i as u32);
        }
        let total_demand: f64 = demand.iter().sum();
        if !(total_demand.is_finite() && total_demand > 0.0) {
            return Err(invalid(format!(
                "total composite demand must be > 0, got {total_demand}"
            )));
        }

        let n_pbs = instance.base_points.len();
        let mut pb_index = HashMap::with_capacity(n_pbs);
        let mut pb_region = Vec::with_capacity(n_pbs);
        let mut region_pbs = vec![Vec::new(); n_regions];
        let mut pb_allowed_types = Vec::with_capacity(n_pbs);
        let mut allowed = vec![false; n_pbs * n_types];
        let mut min_group = vec![1u32; n_pbs * n_types];
        let mut unknown_region_pbs = 0usize;
        for (j, pb) in instance.base_points.iter().enumerate() {
            let ctx = format!("base point pb_id={}", pb.pb_id);
            if pb_index.insert(pb.pb_id, j).is_some() {
                return Err(invalid(format!("duplicate pb_id {}", pb.pb_id)));
            }
            match region_index.get(&pb.region_id) {
                Some(&r) => {
                    pb_region.push(Some(r as u32));
                    region_pbs[r].push(j as u32);
                }
                None => {
                    pb_region.push(None);
                    unknown_region_pbs += 1;
                }
            }
            if pb.min_paired_units == 0 {
                return Err(invalid(format!("{ctx} min_paired_units must be >= 1")));
            }
            if pb.max_units < pb.min_paired_units {
                return Err(invalid(format!(
                    "{ctx} has max_units={} < min_paired_units={}",
                    pb.max_units, pb.min_paired_units
                )));
            }
            let interior_high_risk =
                pb.zone_tier == ZoneTier::HighArmedRisk && !pb.is_perimeter_access;
            let mut types = Vec::with_capacity(pb.allowed_unit_types.len());
            for name in &pb.allowed_unit_types {
                let &t = unit_type_index
                    .get(name)
                    .ok_or_else(|| invalid(format!("{ctx} allows unknown unit type '{name}'")))?;
                if allowed[j * n_types + t] {
                    return Err(invalid(format!("{ctx} lists unit type '{name}' twice")));
                }
                allowed[j * n_types + t] = true;
                let catalog_min = if interior_high_risk {
                    unit_types[t].high_risk_min_paired.unwrap_or(1)
                } else {
                    1
                };
                let group = pb.min_paired_units.max(catalog_min);
                if pb.max_units < group {
                    return Err(invalid(format!(
                        "{ctx} has max_units={} but '{name}' requires {group} paired units there",
                        pb.max_units
                    )));
                }
                min_group[j * n_types + t] = group;
                types.push(t);
            }
            types.sort_unstable();
            pb_allowed_types.push(types);
        }
        if unknown_region_pbs > 0 {
            warnings.push(format!(
                "{unknown_region_pbs} base point(s) reference a region_id absent from `regions`; \
                 they stay usable but no per-region max_units cap applies to them"
            ));
        }

        let mut buckets: Vec<Vec<CoverageEdge>> = vec![Vec::new(); n_types * n_pbs];
        let mut seen = HashSet::with_capacity(instance.travel_pb_to_cell.len());
        for e in &instance.travel_pb_to_cell {
            let ctx = format!(
                "travel_pb_to_cell (pb_id={}, cell_id={})",
                e.pb_id, e.cell_id
            );
            let &j = pb_index
                .get(&e.pb_id)
                .ok_or_else(|| invalid(format!("{ctx} references unknown pb_id")))?;
            let &i = cell_index
                .get(&e.cell_id)
                .ok_or_else(|| invalid(format!("{ctx} references unknown cell_id")))?;
            if !seen.insert((j, i)) {
                return Err(invalid(format!("{ctx} appears more than once")));
            }
            check_range(
                &format!("{ctx} car_minutes"),
                e.car_minutes,
                0.0,
                f64::INFINITY,
            )?;
            check_range(
                &format!("{ctx} moto_minutes"),
                e.moto_minutes,
                0.0,
                f64::INFINITY,
            )?;
            check_range(
                &format!("{ctx} perimeter_factor"),
                e.perimeter_factor,
                0.0,
                1.0,
            )?;
            let gamma = e.perimeter_factor;
            let tier = instance.microzones[i].zone_tier;
            for (t, u) in unit_types.iter().enumerate() {
                if !allowed[j * n_types + t] {
                    continue;
                }
                // Attenuated perimeter edges (gamma < 1) reach border cells of a
                // restricted zone without entering it, so they bypass the tier rule.
                if !(u.allows_tier(tier) || gamma < 1.0) {
                    continue;
                }
                let minutes = if u.uses_moto_time {
                    e.moto_minutes
                } else {
                    e.car_minutes
                };
                if minutes > u.t_cutoff_min {
                    continue;
                }
                let p = u.p_max * gamma / (1.0 + (u.kappa * (minutes - u.tau_sla_min)).exp());
                if p > 0.0 {
                    buckets[t * n_pbs + j].push(CoverageEdge {
                        cell: i as u32,
                        p,
                        q: 1.0 - p,
                        t: minutes,
                    });
                }
            }
        }
        drop(seen);
        let mut cov_offsets = Vec::with_capacity(buckets.len() + 1);
        let mut cov_edges = Vec::with_capacity(buckets.iter().map(Vec::len).sum());
        cov_offsets.push(0);
        for mut bucket in buckets {
            bucket.sort_unstable_by_key(|e| e.cell);
            cov_edges.extend(bucket);
            cov_offsets.push(cov_edges.len());
        }

        let mut link_map: HashMap<(usize, usize), (f64, f64)> =
            HashMap::with_capacity(instance.travel_pb_to_pb.len() * 2);
        for e in &instance.travel_pb_to_pb {
            let ctx = format!(
                "travel_pb_to_pb (from_pb_id={}, to_pb_id={})",
                e.from_pb_id, e.to_pb_id
            );
            let &from = pb_index
                .get(&e.from_pb_id)
                .ok_or_else(|| invalid(format!("{ctx} references unknown from_pb_id")))?;
            let &to = pb_index
                .get(&e.to_pb_id)
                .ok_or_else(|| invalid(format!("{ctx} references unknown to_pb_id")))?;
            check_range(
                &format!("{ctx} car_minutes"),
                e.car_minutes,
                0.0,
                f64::INFINITY,
            )?;
            check_range(
                &format!("{ctx} moto_minutes"),
                e.moto_minutes,
                0.0,
                f64::INFINITY,
            )?;
            if from == to {
                continue;
            }
            if link_map
                .insert((from, to), (e.car_minutes, e.moto_minutes))
                .is_some()
            {
                return Err(invalid(format!("{ctx} appears more than once")));
            }
        }
        // The ETL may emit only one direction of a pair; mirror it so that
        // reachability is symmetric unless the instance says otherwise.
        let mut mirrored: Vec<((usize, usize), (f64, f64))> = link_map
            .iter()
            .filter(|((from, to), _)| !link_map.contains_key(&(*to, *from)))
            .map(|(&(from, to), &times)| ((to, from), times))
            .collect();
        if !mirrored.is_empty() {
            warnings.push(format!(
                "{} travel_pb_to_pb pair(s) had no reverse direction; the forward time was mirrored",
                mirrored.len()
            ));
        }
        let mut all_links: Vec<((usize, usize), (f64, f64))> = link_map.into_iter().collect();
        all_links.append(&mut mirrored);
        all_links.sort_unstable_by_key(|&(key, _)| key);
        let mut link_offsets = vec![0usize; n_pbs + 1];
        let mut links = Vec::with_capacity(all_links.len());
        for ((from, to), (car_minutes, moto_minutes)) in all_links {
            link_offsets[from + 1] += 1;
            links.push(PbLink {
                to: to as u32,
                car_minutes,
                moto_minutes,
            });
        }
        for j in 0..n_pbs {
            link_offsets[j + 1] += link_offsets[j];
        }

        Ok(Problem {
            params: params.clone(),
            instance_id: instance.metadata.instance_id.clone(),
            warnings,
            unit_types,
            cell_ids: instance.microzones.iter().map(|c| c.cell_id).collect(),
            demand,
            cell_region,
            cell_tier: instance.microzones.iter().map(|c| c.zone_tier).collect(),
            total_demand,
            pb_ids: instance.base_points.iter().map(|b| b.pb_id).collect(),
            pb_region,
            pb_tier: instance.base_points.iter().map(|b| b.zone_tier).collect(),
            pb_is_perimeter: instance
                .base_points
                .iter()
                .map(|b| b.is_perimeter_access)
                .collect(),
            pb_max_units: instance.base_points.iter().map(|b| b.max_units).collect(),
            pb_min_paired: instance
                .base_points
                .iter()
                .map(|b| b.min_paired_units)
                .collect(),
            pb_allowed_types,
            region_ids: instance
                .regions
                .iter()
                .map(|r| r.region_id.clone())
                .collect(),
            region_names: instance.regions.iter().map(|r| r.name.clone()).collect(),
            region_floor: instance.regions.iter().map(|r| r.coverage_floor).collect(),
            region_max_response_min: instance
                .regions
                .iter()
                .map(|r| r.max_response_min)
                .collect(),
            region_max_units: instance.regions.iter().map(|r| r.max_units).collect(),
            region_demand,
            region_cells,
            region_pbs,
            cov_offsets,
            cov_edges,
            link_offsets,
            links,
            allowed,
            min_group,
            cell_index,
            pb_index,
            region_index,
            unit_type_index,
        })
    }

    pub fn n_cells(&self) -> usize {
        self.cell_ids.len()
    }

    pub fn n_pbs(&self) -> usize {
        self.pb_ids.len()
    }

    pub fn n_regions(&self) -> usize {
        self.region_ids.len()
    }

    pub fn n_unit_types(&self) -> usize {
        self.unit_types.len()
    }

    /// Cells covered by one unit of type `t` at base point `pb`, ascending by
    /// cell. Empty when `t` is not allowed at `pb`.
    #[inline]
    pub fn coverage(&self, t: usize, pb: usize) -> &[CoverageEdge] {
        let k = t * self.n_pbs() + pb;
        &self.cov_edges[self.cov_offsets[k]..self.cov_offsets[k + 1]]
    }

    /// Total number of coverage edges over all `(t, pb)`.
    pub fn n_coverage_edges(&self) -> usize {
        self.cov_edges.len()
    }

    /// Doctrine eligibility: may a unit of type `t` be stationed at `pb`?
    #[inline]
    pub fn is_allowed(&self, pb: usize, t: usize) -> bool {
        self.allowed[pb * self.n_unit_types() + t]
    }

    /// Minimum number of type-`t` units that must be co-located at `pb` if any
    /// is placed there: `max(pb.min_paired_units, catalog high_risk_min_paired)`
    /// with the catalog term applying only at interior `HighArmedRisk` PBs.
    /// `1` means no pairing constraint.
    #[inline]
    pub fn min_group(&self, pb: usize, t: usize) -> u32 {
        self.min_group[pb * self.n_unit_types() + t]
    }

    /// Outgoing reposition links of `pb`, ascending by target index.
    #[inline]
    pub fn pb_links(&self, pb: usize) -> &[PbLink] {
        &self.links[self.link_offsets[pb]..self.link_offsets[pb + 1]]
    }

    /// Reposition minutes for a unit of type `t`; `Some(0.0)` when `from == to`,
    /// `None` when the pair is beyond the instance's sparse cap.
    pub fn pb_travel_minutes(&self, from: usize, to: usize, t: usize) -> Option<f64> {
        if from == to {
            return Some(0.0);
        }
        let links = self.pb_links(from);
        let k = links.binary_search_by_key(&(to as u32), |l| l.to).ok()?;
        Some(if self.unit_types[t].uses_moto_time {
            links[k].moto_minutes
        } else {
            links[k].car_minutes
        })
    }

    pub fn cell_index(&self, cell_id: u32) -> Option<usize> {
        self.cell_index.get(&cell_id).copied()
    }

    pub fn pb_index(&self, pb_id: u32) -> Option<usize> {
        self.pb_index.get(&pb_id).copied()
    }

    pub fn region_index(&self, region_id: &str) -> Option<usize> {
        self.region_index.get(region_id).copied()
    }

    pub fn unit_type_index(&self, unit_type: &str) -> Option<usize> {
        self.unit_type_index.get(unit_type).copied()
    }
}
