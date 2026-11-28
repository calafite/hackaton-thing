//! clap front-end: `serve` (default), `plan`, `rebalance`.

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand};
use serde::Serialize;
use serde_json::{Map, Value};
use solver_core::model::{Preset, RebalanceSolverOpts, SCHEMA_VERSION, SolverOpts, UnitStatus};
use solver_core::{PlanRequest, RebalanceRequest};

use crate::error::ApiError;
use crate::server::{self, AppState};
use crate::store::load_instance_file;

#[derive(Debug, Parser)]
#[command(
    name = "solver",
    about = "PatrolOpt solver: HTTP API (default) and one-shot plan / rebalance CLI",
    args_conflicts_with_subcommands = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
    #[command(flatten)]
    pub serve: ServeArgs,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Start the HTTP API (the default when no subcommand is given).
    Serve(ServeArgs),
    /// Shift planning & fleet sizing; prints the PlanResponse JSON to stdout.
    Plan(PlanArgs),
    /// Dynamic redeployment; prints the RebalanceResponse JSON to stdout.
    Rebalance(RebalanceArgs),
}

#[derive(Debug, Clone, Args)]
pub struct ServeArgs {
    #[arg(long, default_value_t = 8080)]
    pub port: u16,
    #[arg(long, default_value = "127.0.0.1")]
    pub host: IpAddr,
    /// Directory holding `<ref>.json` instance artefacts resolved by `instance_ref`.
    #[arg(long, default_value = "../data/processed")]
    pub instances_dir: PathBuf,
}

#[derive(Debug, Args)]
pub struct PlanArgs {
    /// Path to an instance artefact (schemas/instance.v1.schema.json).
    #[arg(long)]
    pub instance: PathBuf,
    /// stable_low_move | balanced | max_response
    #[arg(long, default_value = "balanced", value_parser = parse_preset)]
    pub preset: Preset,
    /// Solver algorithm name passed through as `solver.algo` (e.g. ils).
    #[arg(long)]
    pub algo: Option<String>,
    /// Upper bound on the total shift fleet.
    #[arg(long)]
    pub p_max: u32,
    /// Search budget per sizing point: "100ms", "2s" or plain milliseconds.
    #[arg(long, value_parser = parse_budget_ms)]
    pub budget: Option<u64>,
    #[arg(long, allow_hyphen_values = true)]
    pub seed: Option<i64>,
    /// Shift id from the instance's `time_windows` catalog.
    #[arg(long)]
    pub time_window: Option<String>,
    /// Local hour (0-23), resolved to the enclosing time window.
    #[arg(long, value_parser = clap::value_parser!(u32).range(0..=23))]
    pub hour_of_day: Option<u32>,
    /// Write the response here instead of stdout.
    #[arg(long)]
    pub out: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct RebalanceArgs {
    /// Path to an instance artefact (schemas/instance.v1.schema.json).
    #[arg(long)]
    pub instance: PathBuf,
    /// Fleet-state JSON. Accepted shapes: (a) a full RebalanceRequest
    /// (schemas/rebalance_request.v1.schema.json; its instance / instance_ref
    /// are ignored in favour of --instance), (b) an object with just
    /// `{"units": [...]}` (optionally `preset`, `overrides`, `solver`), or
    /// (c) a bare JSON array of unit-status objects. Command-line --preset /
    /// --seed / --budget override values found in the file.
    #[arg(long)]
    pub state: PathBuf,
    /// stable_low_move | balanced | max_response (default: file value, else balanced)
    #[arg(long, value_parser = parse_preset)]
    pub preset: Option<Preset>,
    /// Search budget: "100ms", "2s" or plain milliseconds.
    #[arg(long, value_parser = parse_budget_ms)]
    pub budget: Option<u64>,
    #[arg(long, allow_hyphen_values = true)]
    pub seed: Option<i64>,
    /// Shift id from the instance's `time_windows` catalog.
    #[arg(long)]
    pub time_window: Option<String>,
    /// Local hour (0-23), resolved to the enclosing time window.
    #[arg(long, value_parser = clap::value_parser!(u32).range(0..=23))]
    pub hour_of_day: Option<u32>,
    /// Write the response here instead of stdout.
    #[arg(long)]
    pub out: Option<PathBuf>,
}

/// "100ms" | "2s" | "1.5s" | "250" (plain ms) → whole milliseconds, >= 1.
pub fn parse_budget_ms(s: &str) -> Result<u64, String> {
    let t = s.trim();
    let (num, scale) = if let Some(n) = t.strip_suffix("ms") {
        (n, 1.0)
    } else if let Some(n) = t.strip_suffix('s') {
        (n, 1000.0)
    } else {
        (t, 1.0)
    };
    let v: f64 = num
        .trim()
        .parse()
        .map_err(|_| format!("invalid budget {s:?}: expected e.g. 100ms, 2s or 250"))?;
    let ms = (v * scale).round();
    if !ms.is_finite() || !(1.0..=u32::MAX as f64).contains(&ms) {
        return Err(format!(
            "invalid budget {s:?}: must be between 1ms and ~49 days"
        ));
    }
    Ok(ms as u64)
}

fn parse_preset(s: &str) -> Result<Preset, String> {
    serde_json::from_value(Value::String(s.to_owned()))
        .map_err(|_| format!("unknown preset {s:?}: stable_low_move | balanced | max_response"))
}

pub fn run(cli: Cli) -> Result<(), ApiError> {
    match cli.command {
        None => run_serve(cli.serve),
        Some(Command::Serve(a)) => run_serve(a),
        Some(Command::Plan(a)) => run_plan(a),
        Some(Command::Rebalance(a)) => run_rebalance(a),
    }
}

fn run_serve(a: ServeArgs) -> Result<(), ApiError> {
    let addr = SocketAddr::new(a.host, a.port);
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| ApiError::internal(format!("tokio runtime: {e}")))?
        .block_on(server::serve(addr, AppState::new(a.instances_dir)))
        .map_err(|e| ApiError::internal(format!("server on {addr}: {e}")))
}

fn emit<T: Serialize>(resp: &T, out: Option<&Path>) -> Result<(), ApiError> {
    let text = serde_json::to_string_pretty(resp)
        .map_err(|e| ApiError::internal(format!("serialising response: {e}")))?;
    match out {
        Some(p) => std::fs::write(p, text + "\n")
            .map_err(|e| ApiError::internal(format!("writing {}: {e}", p.display()))),
        None => {
            println!("{text}");
            Ok(())
        }
    }
}

fn run_plan(a: PlanArgs) -> Result<(), ApiError> {
    let instance = load_instance_file(&a.instance)?;
    let solver = (a.algo.is_some() || a.seed.is_some() || a.budget.is_some()).then(|| SolverOpts {
        algo: a.algo.clone(),
        seed: a.seed,
        budget_ms: a.budget,
    });
    let req = PlanRequest {
        time_window: a.time_window.clone(),
        hour_of_day: a.hour_of_day,
        schema: SCHEMA_VERSION,
        instance_ref: None,
        instance: None,
        preset: Some(a.preset),
        overrides: None,
        p_max: a.p_max,
        fleet_pool: None,
        busy_units: Vec::new(),
        sla: None,
        solver,
    };
    let resp = solver_core::plan(&instance, &req)?;
    emit(&resp, a.out.as_deref())
}

/// See `RebalanceArgs::state` for the accepted file shapes.
pub fn rebalance_request_from_state(
    state: Value,
    preset: Option<Preset>,
    seed: Option<i64>,
    budget_ms: Option<u64>,
) -> Result<RebalanceRequest, ApiError> {
    let bad = |e: serde_json::Error, what: &str| {
        ApiError::invalid_request(format!("state file: {what}: {e}"))
    };
    let mut obj: Map<String, Value> = match state {
        Value::Array(units) => Map::from_iter([("units".to_owned(), Value::Array(units))]),
        Value::Object(o) => o,
        _ => {
            return Err(ApiError::invalid_request(
                "state file must be a JSON object with `units` or an array of unit statuses",
            ));
        }
    };
    let units: Vec<UnitStatus> = serde_json::from_value(
        obj.remove("units")
            .ok_or_else(|| ApiError::invalid_request("state file: missing `units`"))?,
    )
    .map_err(|e| bad(e, "units"))?;
    let file_preset: Option<Preset> = match obj.remove("preset") {
        None | Some(Value::Null) => None,
        Some(v) => Some(serde_json::from_value(v).map_err(|e| bad(e, "preset"))?),
    };
    let overrides = match obj.remove("overrides") {
        None | Some(Value::Null) => None,
        Some(Value::Object(m)) => Some(m),
        Some(_) => {
            return Err(ApiError::invalid_request(
                "state file: `overrides` must be an object",
            ));
        }
    };
    let mut solver: RebalanceSolverOpts = match obj.remove("solver") {
        None | Some(Value::Null) => RebalanceSolverOpts::default(),
        Some(v) => serde_json::from_value(v).map_err(|e| bad(e, "solver"))?,
    };
    let time_window: Option<String> = match obj.remove("time_window") {
        None | Some(Value::Null) => None,
        Some(v) => Some(serde_json::from_value(v).map_err(|e| bad(e, "time_window"))?),
    };
    let hour_of_day: Option<u32> = match obj.remove("hour_of_day") {
        None | Some(Value::Null) => None,
        Some(v) => Some(serde_json::from_value(v).map_err(|e| bad(e, "hour_of_day"))?),
    };
    for ignored in ["schema", "instance", "instance_ref"] {
        obj.remove(ignored);
    }
    if let Some(k) = obj.keys().next() {
        return Err(ApiError::invalid_request(format!(
            "state file: unknown field `{k}`"
        )));
    }
    solver.seed = seed.or(solver.seed);
    solver.budget_ms = budget_ms.or(solver.budget_ms);
    Ok(RebalanceRequest {
        time_window,
        hour_of_day,
        schema: SCHEMA_VERSION,
        instance_ref: None,
        instance: None,
        preset: preset.or(file_preset),
        units,
        overrides,
        solver: (solver != RebalanceSolverOpts::default()).then_some(solver),
    })
}

fn run_rebalance(a: RebalanceArgs) -> Result<(), ApiError> {
    let instance = load_instance_file(&a.instance)?;
    let bytes = std::fs::read(&a.state)
        .map_err(|e| ApiError::invalid_request(format!("reading {}: {e}", a.state.display())))?;
    let state: Value = serde_json::from_slice(&bytes)
        .map_err(|e| ApiError::from_json(&e, "state file", "invalid_request"))?;
    let mut req = rebalance_request_from_state(state, a.preset, a.seed, a.budget)?;
    req.time_window = a.time_window.or(req.time_window);
    req.hour_of_day = a.hour_of_day.or(req.hour_of_day);
    let resp = solver_core::rebalance(&instance, &req)?;
    emit(&resp, a.out.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn budget_parsing() {
        assert_eq!(parse_budget_ms("100ms"), Ok(100));
        assert_eq!(parse_budget_ms("2s"), Ok(2000));
        assert_eq!(parse_budget_ms("1.5s"), Ok(1500));
        assert_eq!(parse_budget_ms("250"), Ok(250));
        assert_eq!(parse_budget_ms(" 80 ms "), Ok(80));
        for bad in ["", "ms", "abc", "-5ms", "0", "0ms", "1m", "NaNs", "infs"] {
            assert!(parse_budget_ms(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn time_window_flags() {
        let plan = ["solver", "plan", "--instance", "i", "--p-max", "3"];
        let c =
            Cli::try_parse_from(plan.into_iter().chain(["--time-window", "evening_rush"])).unwrap();
        match c.command {
            Some(Command::Plan(p)) => {
                assert_eq!(p.time_window.as_deref(), Some("evening_rush"));
                assert_eq!(p.hour_of_day, None);
            }
            other => panic!("{other:?}"),
        }
        let rebalance = ["solver", "rebalance", "--instance", "i", "--state", "s"];
        let c = Cli::try_parse_from(rebalance.into_iter().chain(["--hour-of-day", "23"])).unwrap();
        match c.command {
            Some(Command::Rebalance(r)) => assert_eq!(r.hour_of_day, Some(23)),
            other => panic!("{other:?}"),
        }
        assert!(Cli::try_parse_from(plan.into_iter().chain(["--hour-of-day", "24"])).is_err());

        let req = rebalance_request_from_state(
            json!({"units": [], "time_window": "late_night", "hour_of_day": 2}),
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(req.time_window.as_deref(), Some("late_night"));
        assert_eq!(req.hour_of_day, Some(2));
    }

    #[test]
    fn documented_commands_parse() {
        let c = Cli::try_parse_from(["solver", "--port", "8080"]).unwrap();
        assert!(c.command.is_none());
        assert_eq!(c.serve.port, 8080);
        let c = Cli::try_parse_from([
            "solver",
            "plan",
            "--instance",
            "i.json",
            "--algo",
            "ils",
            "--p-max",
            "30",
            "--budget",
            "100ms",
            "--seed",
            "1",
        ])
        .unwrap();
        match c.command {
            Some(Command::Plan(p)) => {
                assert_eq!((p.p_max, p.budget, p.seed), (30, Some(100), Some(1)));
                assert_eq!(p.preset, Preset::Balanced);
            }
            other => panic!("{other:?}"),
        }
        let c = Cli::try_parse_from([
            "solver",
            "rebalance",
            "--instance",
            "i.json",
            "--state",
            "s.json",
            "--preset",
            "balanced",
            "--seed",
            "1",
        ])
        .unwrap();
        assert!(matches!(c.command, Some(Command::Rebalance(_))));
        assert!(
            Cli::try_parse_from([
                "solver",
                "plan",
                "--instance",
                "i",
                "--p-max",
                "3",
                "--preset",
                "nope"
            ])
            .is_err()
        );
    }

    #[test]
    fn state_file_shapes() {
        let unit = json!({"unit_id": "RP-1", "unit_type": "StandardPatrol", "state": "Available", "current_pb_id": 3});
        let from_array = rebalance_request_from_state(json!([unit]), None, Some(7), None).unwrap();
        assert_eq!(from_array.units.len(), 1);
        assert_eq!(from_array.solver.as_ref().unwrap().seed, Some(7));

        let full = json!({
            "schema": 1, "instance_ref": "ignored", "preset": "max_response",
            "units": [unit], "solver": {"seed": 3, "budget_ms": 15}
        });
        let r = rebalance_request_from_state(full.clone(), None, None, Some(40)).unwrap();
        assert_eq!(r.preset, Some(Preset::MaxResponse));
        assert_eq!(r.instance_ref, None);
        let s = r.solver.unwrap();
        assert_eq!((s.seed, s.budget_ms), (Some(3), Some(40)));
        let r = rebalance_request_from_state(full, Some(Preset::Balanced), None, None).unwrap();
        assert_eq!(r.preset, Some(Preset::Balanced));

        assert!(
            rebalance_request_from_state(json!({"bogus": 1, "units": []}), None, None, None)
                .is_err()
        );
        assert!(rebalance_request_from_state(json!({}), None, None, None).is_err());
        assert!(rebalance_request_from_state(json!(3), None, None, None).is_err());
    }
}
