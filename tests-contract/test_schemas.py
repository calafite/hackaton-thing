"""Cross-tier contract smoke checks and JSON schema validation against specs/06 examples."""

import copy
import json
import re
from pathlib import Path

import pytest
from jsonschema import Draft202012Validator, ValidationError
from referencing import Registry, Resource

ROOT_DIR = Path(__file__).resolve().parent.parent
SCHEMAS_DIR = ROOT_DIR / "schemas"
SPEC_06_PATH = ROOT_DIR / "specs" / "06-engine-api-and-ui-presets.md"

# Canonical §3.1-§3.3 payloads matching specs/06-engine-api-and-ui-presets.md.
INSTANCE_EXAMPLE = {
    "schema": 1,
    "metadata": {
        "instance_id": "sao-paulo-v1",
        "region_name": "sao-paulo",
        "data_source": "ssp_sp+geosampa+osm",
        "synthetic_fallback_used": False,
        "demand_epsilon_base": 0.05,
        "default_time_window": "evening_rush",
    },
    "time_windows": [
        {
            "id": "morning_commute",
            "label": "Morning Commute (06:00-10:00)",
            "start_hour": 6,
            "end_hour": 10,
            "day_type": "weekday",
            "car_travel_multiplier": 1.30,
            "moto_travel_multiplier": 1.12,
        },
        {
            "id": "afternoon",
            "label": "Afternoon Commercial (10:00-17:00)",
            "start_hour": 10,
            "end_hour": 17,
            "day_type": "weekday",
            "car_travel_multiplier": 1.20,
            "moto_travel_multiplier": 1.08,
        },
        {
            "id": "evening_rush",
            "label": "Evening Rush (17:00-22:00)",
            "start_hour": 17,
            "end_hour": 22,
            "day_type": "all",
            "car_travel_multiplier": 1.55,
            "moto_travel_multiplier": 1.20,
        },
        {
            "id": "late_night",
            "label": "Late Night (22:00-06:00)",
            "start_hour": 22,
            "end_hour": 6,
            "day_type": "all",
            "car_travel_multiplier": 0.90,
            "moto_travel_multiplier": 0.90,
        },
    ],
    "unit_catalog": [
        {
            "unit_type": "StandardPatrol",
            "unit_cost": 1.0,
            "p_max": 0.88,
            "tau_sla_min": 5.0,
            "kappa": 1.0,
            "t_cutoff_min": 12.0,
            "allowed_zone_tiers": ["RegularUrban"],
            "high_risk_min_paired": None,
            "available_units": 14,
        },
        {
            "unit_type": "MotoPatrol",
            "unit_cost": 0.65,
            "p_max": 0.85,
            "tau_sla_min": 4.0,
            "kappa": 1.1,
            "t_cutoff_min": 10.0,
            "allowed_zone_tiers": ["RegularUrban", "RestrictedRoad"],
            "high_risk_min_paired": None,
        },
        {
            "unit_type": "TacticalUnit",
            "unit_cost": 2.2,
            "p_max": 0.92,
            "tau_sla_min": 6.0,
            "kappa": 0.9,
            "t_cutoff_min": 14.0,
            "allowed_zone_tiers": ["RegularUrban", "RestrictedRoad", "HighArmedRisk"],
            "high_risk_min_paired": 2,
        },
    ],
    "regions": [
        {
            "region_id": "dp_001_se",
            "name": "01º DP - Sé",
            "coverage_floor": 0.60,
            "max_response_min": 6.0,
            "max_units": 8,
            "pop_density": 12450.0,
            "pop_age_index": 0.48,
        }
    ],
    "microzones": [
        {
            "cell_id": 0,
            "h3_index": "89a8100c2abffff",
            "lat": -23.5505,
            "lon": -46.6333,
            "region_id": "dp_001_se",
            "zone_tier": "RegularUrban",
            "weighted_crimes": 14.5,
            "pop_density_norm": 0.42,
            "pop_age_norm": 0.48,
            "circulation_poi_norm": 0.96,
            "vulnerability_norm": 0.58,
            "by_time_window": {
                "morning_commute": {
                    "weighted_crimes": 11.2,
                    "circulation_poi_norm": 0.92,
                },
                "evening_rush": {
                    "weighted_crimes": 22.8,
                    "circulation_poi_norm": 0.98,
                },
                "late_night": {
                    "weighted_crimes": 9.4,
                    "circulation_poi_norm": 0.25,
                    "zone_tier": "RestrictedRoad",
                },
            },
        }
    ],
    "base_points": [
        {
            "pb_id": 0,
            "external_id": "osm_node_18392011",
            "name": "Praça da Sé / Av. Rangel Pestana",
            "lat": -23.5512,
            "lon": -46.6341,
            "region_id": "dp_001_se",
            "zone_tier": "RegularUrban",
            "is_perimeter_access": False,
            "allowed_unit_types": ["StandardPatrol", "MotoPatrol", "TacticalUnit"],
            "min_paired_units": 1,
            "max_units": 2,
        }
    ],
    "travel_pb_to_cell": [
        {
            "pb_id": 0,
            "cell_id": 0,
            "car_minutes": 1.4,
            "moto_minutes": 1.1,
            "perimeter_factor": 1.0,
        }
    ],
    "travel_pb_to_pb": [
        {"from_pb_id": 0, "to_pb_id": 1, "car_minutes": 3.2, "moto_minutes": 2.4}
    ],
}

PLAN_REQUEST_EXAMPLE = {
    "schema": 1,
    "instance_ref": "sao-paulo-v1",
    "time_window": "evening_rush",
    "preset": "balanced",
    "p_max": 30,
    "fleet_pool": {
        "StandardPatrol": 20,
        "MotoPatrol": 6,
        "TacticalUnit": 4,
    },
    "busy_units": [
        {
            "unit_id": "RP-09",
            "unit_type": "StandardPatrol",
            "incident_cell_id": 412,
            "release_eta_min": 22.0,
        }
    ],
    "sla": {
        "min_coverage_pct": 85.0,
        "max_mean_response_min": 5.0,
        "elbow_min_marginal_gain_pct": 0.8,
    },
    "solver": {
        "algo": "ils",
        "seed": 1,
        "budget_ms": 80,
    },
}

PLAN_RESPONSE_EXAMPLE = {
    "schema": 1,
    "recommended_p": 18,
    "recommendation_basis": "sla_target_met",
    "elbow_p": 19,
    "summary_banner": (
        "Recommended optimal fleet for Evening Rush (17:00-22:00): 18 units "
        "(17 available at Base Points + 1 pre-committed busy; covers 86.2% of weighted risk "
        "at 4.7 min mean response; above 19 units, marginal gain drops below 0.8% per unit)."
    ),
    "sizing_curve": [
        {
            "p": 1,
            "pct_risk_covered": 0.0,
            "marginal_risk_gain_pct": 0.0,
            "mean_response_time_min": 15.0,
            "worst_region_coverage_pct": 0.0,
            "equity_floors_met": False,
            "sla_met": False,
        },
        {
            "p": 2,
            "pct_risk_covered": 14.8,
            "marginal_risk_gain_pct": 14.8,
            "mean_response_time_min": 11.9,
            "worst_region_coverage_pct": 0.0,
            "equity_floors_met": False,
            "sla_met": False,
        },
    ],
    "recommended_allocation": {
        "p": 18,
        "assignments": [
            {"unit_id": "RP-01", "unit_type": "StandardPatrol", "pb_id": 0},
            {"unit_id": "TAT-01", "unit_type": "TacticalUnit", "pb_id": 14},
            {"unit_id": "TAT-02", "unit_type": "TacticalUnit", "pb_id": 14},
        ],
        "per_region": [
            {
                "region_id": "dp_001_se",
                "coverage_pct": 89.4,
                "floor_pct": 60.0,
                "mean_response_min": 3.8,
                "floor_met": True,
            }
        ],
    },
    "meta": {"algo": "ils", "seed": 1, "elapsed_ms": 42, "time_window": "evening_rush"},
}

REBALANCE_REQUEST_EXAMPLE = {
    "schema": 1,
    "instance_ref": "sao-paulo-v1",
    "hour_of_day": 18,
    "preset": "balanced",
    "units": [
        {
            "unit_id": "RP-01",
            "unit_type": "StandardPatrol",
            "state": "BusyOnIncident",
            "incident_cell_id": 412,
            "release_eta_min": 25.0,
            "prior_pb_id": 0,
        },
        {
            "unit_id": "RP-02",
            "unit_type": "StandardPatrol",
            "state": "Available",
            "current_pb_id": 7,
        },
        {
            "unit_id": "MOTO-01",
            "unit_type": "MotoPatrol",
            "state": "Available",
            "current_pb_id": 11,
        },
    ],
    "overrides": None,
    "solver": {"seed": 1, "budget_ms": 15},
}

REBALANCE_RESPONSE_EXAMPLE = {
    "schema": 1,
    "rebalance_triggered": True,
    "trigger_reason": "coverage_hole_exceeded_hysteresis",
    "relocations": [
        {
            "unit_id": "RP-02",
            "unit_type": "StandardPatrol",
            "from_pb_id": 7,
            "to_pb_id": 0,
            "transit_minutes": 6.7,
            "reason": "Backfills high-exposure gap opened in 01º DP - Sé",
        }
    ],
    "metrics": {
        "pre_incident_coverage_pct": 86.2,
        "degraded_coverage_pct": 78.9,
        "post_rebalance_coverage_pct": 84.1,
        "hole_recovered_pct": 71.2,
        "units_moved": 1,
        "total_transit_minutes": 6.7,
    },
    "meta": {"seed": 1, "elapsed_ms": 2, "time_window": "evening_rush"},
}


def load_schema(name: str) -> dict:
    return json.loads((SCHEMAS_DIR / name).read_text(encoding="utf-8"))


def get_registry() -> Registry:
    instance_doc = load_schema("instance.v1.schema.json")
    resource = Resource.from_contents(instance_doc)
    return Registry().with_resource("instance.v1.schema.json", resource)


def make_validator(schema_name: str, registry: Registry | None = None) -> Draft202012Validator:
    reg = registry if registry is not None else get_registry()
    return Draft202012Validator(load_schema(schema_name), registry=reg)


def strip_time_of_day_fields(
    instance: dict | None = None,
    request: dict | None = None,
    response: dict | None = None,
) -> dict:
    """Return a deep-copied payload with all optional time-of-day extensions omitted."""
    if instance is not None:
        doc = copy.deepcopy(instance)
        doc["metadata"].pop("default_time_window", None)
        doc.pop("time_windows", None)
        for cell in doc["microzones"]:
            cell.pop("by_time_window", None)
        for edge in doc["travel_pb_to_cell"]:
            edge.pop("congestion_by_window", None)
        for edge in doc["travel_pb_to_pb"]:
            edge.pop("congestion_by_window", None)
        return doc
    if request is not None:
        doc = copy.deepcopy(request)
        doc.pop("time_window", None)
        doc.pop("hour_of_day", None)
        return doc
    if response is not None:
        doc = copy.deepcopy(response)
        doc["meta"].pop("time_window", None)
        return doc
    raise ValueError("At least one payload must be provided")


def extract_spec06_json_blocks() -> list[dict]:
    """Extract the 5 §3.1-§3.3 JSON code blocks from specs/06-engine-api-and-ui-presets.md."""
    text = SPEC_06_PATH.read_text(encoding="utf-8")
    section_3_match = re.search(
        r"^### 3\.1 .*?(?=^### 3\.4 )", text, flags=re.MULTILINE | re.DOTALL
    )
    assert section_3_match is not None, "Could not locate §3.1-§3.3 in specs/06"
    blocks = re.findall(r"```json\s*\n(.*?)\n```", section_3_match.group(0), flags=re.DOTALL)
    return [json.loads(block) for block in blocks]


def test_schema_files_parse_and_meta() -> None:
    schema_names = [
        "instance.v1.schema.json",
        "plan_request.v1.schema.json",
        "plan_response.v1.schema.json",
        "rebalance_request.v1.schema.json",
        "rebalance_response.v1.schema.json",
    ]
    assert not (SCHEMAS_DIR / "solution.v1.schema.json").exists()

    registry = get_registry()
    for name in schema_names:
        path = SCHEMAS_DIR / name
        assert path.exists(), f"Missing schema {name}"
        doc = json.loads(path.read_text(encoding="utf-8"))
        assert doc.get("$schema") == "https://json-schema.org/draft/2020-12/schema"
        assert doc.get("$id")
        assert doc["properties"]["schema"]["const"] == 1

        validator = Draft202012Validator(Draft202012Validator.META_SCHEMA, registry=registry)
        validator.validate(doc)


def test_canonical_examples_validation() -> None:
    registry = get_registry()
    cases = [
        ("instance.v1.schema.json", INSTANCE_EXAMPLE),
        ("plan_request.v1.schema.json", PLAN_REQUEST_EXAMPLE),
        ("plan_response.v1.schema.json", PLAN_RESPONSE_EXAMPLE),
        ("rebalance_request.v1.schema.json", REBALANCE_REQUEST_EXAMPLE),
        ("rebalance_response.v1.schema.json", REBALANCE_RESPONSE_EXAMPLE),
    ]
    for schema_name, payload in cases:
        make_validator(schema_name, registry).validate(payload)


def test_spec06_markdown_examples_match_and_validate() -> None:
    blocks = extract_spec06_json_blocks()
    assert len(blocks) == 5

    expected = [
        ("instance.v1.schema.json", INSTANCE_EXAMPLE),
        ("plan_request.v1.schema.json", PLAN_REQUEST_EXAMPLE),
        ("plan_response.v1.schema.json", PLAN_RESPONSE_EXAMPLE),
        ("rebalance_request.v1.schema.json", REBALANCE_REQUEST_EXAMPLE),
        ("rebalance_response.v1.schema.json", REBALANCE_RESPONSE_EXAMPLE),
    ]
    registry = get_registry()
    for parsed_block, (schema_name, canonical) in zip(blocks, expected, strict=True):
        assert parsed_block == canonical
        make_validator(schema_name, registry).validate(parsed_block)


def test_backward_compatible_without_time_of_day_fields() -> None:
    registry = get_registry()
    legacy_instance = strip_time_of_day_fields(instance=INSTANCE_EXAMPLE)
    legacy_instance["regions"][0].pop("pop_density", None)
    legacy_instance["regions"][0].pop("pop_age_index", None)
    legacy_instance["microzones"][0].pop("pop_age_norm", None)

    legacy_plan_req = strip_time_of_day_fields(request=PLAN_REQUEST_EXAMPLE)
    legacy_plan_req.pop("busy_units", None)

    legacy_plan_res = strip_time_of_day_fields(response=PLAN_RESPONSE_EXAMPLE)
    legacy_reb_req = strip_time_of_day_fields(request=REBALANCE_REQUEST_EXAMPLE)
    legacy_reb_res = strip_time_of_day_fields(response=REBALANCE_RESPONSE_EXAMPLE)

    cases = [
        ("instance.v1.schema.json", legacy_instance),
        ("plan_request.v1.schema.json", legacy_plan_req),
        ("plan_response.v1.schema.json", legacy_plan_res),
        ("rebalance_request.v1.schema.json", legacy_reb_req),
        ("rebalance_response.v1.schema.json", legacy_reb_res),
    ]
    for schema_name, payload in cases:
        make_validator(schema_name, registry).validate(payload)


def test_negative_validations() -> None:
    registry = get_registry()
    validator = make_validator("plan_request.v1.schema.json", registry)

    # 1. Wrong schema version
    bad_schema = dict(PLAN_REQUEST_EXAMPLE, schema=2)
    with pytest.raises(ValidationError):
        validator.validate(bad_schema)

    # 2. Unknown extra field (additionalProperties: false)
    bad_extra = dict(PLAN_REQUEST_EXAMPLE, unknown_field="foo")
    with pytest.raises(ValidationError):
        validator.validate(bad_extra)

    # 3. Invalid instance (missing required metadata)
    inst_validator = make_validator("instance.v1.schema.json", registry)
    bad_instance = dict(INSTANCE_EXAMPLE)
    bad_instance.pop("metadata")
    with pytest.raises(ValidationError):
        inst_validator.validate(bad_instance)


def test_instance_demographic_fields_validation() -> None:
    validator = make_validator("instance.v1.schema.json")
    base_instance = strip_time_of_day_fields(instance=INSTANCE_EXAMPLE)
    base_instance["regions"][0].pop("pop_density", None)
    base_instance["regions"][0].pop("pop_age_index", None)
    base_instance["microzones"][0].pop("pop_age_norm", None)

    # Positive: populated optional demographic fields (typical and boundary values)
    for pop_density, pop_age_index, pop_age_norm in [
        (12450.0, 0.48, 0.48),
        (0.0, 0.0, 0.0),
        (5000.0, 1.0, 1.0),
    ]:
        inst = copy.deepcopy(base_instance)
        inst["regions"][0]["pop_density"] = pop_density
        inst["regions"][0]["pop_age_index"] = pop_age_index
        inst["microzones"][0]["pop_age_norm"] = pop_age_norm
        validator.validate(inst)

    # Positive: partial optional demographic fields
    partial_region_only = copy.deepcopy(base_instance)
    partial_region_only["regions"][0]["pop_density"] = 8200.5
    validator.validate(partial_region_only)

    partial_microzone_only = copy.deepcopy(base_instance)
    partial_microzone_only["microzones"][0]["pop_age_norm"] = 0.65
    validator.validate(partial_microzone_only)

    # Negative: out-of-range and wrong-type demographic fields
    invalid_cases = [
        ("microzones", "pop_age_norm", 1.01),
        ("microzones", "pop_age_norm", -0.01),
        ("microzones", "pop_age_norm", "0.48"),
        ("microzones", "pop_age_norm", None),
        ("regions", "pop_density", -0.1),
        ("regions", "pop_density", "12450"),
        ("regions", "pop_density", None),
        ("regions", "pop_age_index", 1.01),
        ("regions", "pop_age_index", -0.01),
        ("regions", "pop_age_index", "0.48"),
        ("regions", "pop_age_index", None),
    ]
    for section, field, bad_value in invalid_cases:
        bad_inst = copy.deepcopy(base_instance)
        bad_inst[section][0][field] = bad_value
        with pytest.raises(ValidationError):
            validator.validate(bad_inst)


def test_plan_request_busy_units_validation() -> None:
    validator = make_validator("plan_request.v1.schema.json")

    base_busy_unit = {
        "unit_id": "RP-09",
        "unit_type": "StandardPatrol",
        "incident_cell_id": 412,
        "release_eta_min": 22.0,
    }

    # Positive: empty array, specs/06 example, boundary values, and inline enriched instance
    for busy_units in [
        [],
        [base_busy_unit],
        [
            {
                "unit_id": "MOTO-02",
                "unit_type": "MotoPatrol",
                "incident_cell_id": 0,
                "release_eta_min": 0.0,
            }
        ],
    ]:
        req = copy.deepcopy(PLAN_REQUEST_EXAMPLE)
        req["busy_units"] = busy_units
        validator.validate(req)

    inline_req = copy.deepcopy(PLAN_REQUEST_EXAMPLE)
    inline_req.pop("instance_ref")
    inline_req["instance"] = copy.deepcopy(INSTANCE_EXAMPLE)
    inline_req["busy_units"] = [copy.deepcopy(base_busy_unit)]
    validator.validate(inline_req)

    # Negative: missing each required field in busy_units item
    for required_field in ("unit_id", "unit_type", "incident_cell_id", "release_eta_min"):
        bad_req = copy.deepcopy(PLAN_REQUEST_EXAMPLE)
        bad_item = copy.deepcopy(base_busy_unit)
        bad_item.pop(required_field)
        bad_req["busy_units"] = [bad_item]
        with pytest.raises(ValidationError):
            validator.validate(bad_req)

    # Negative: invalid values, wrong types, and extra unknown property
    invalid_busy_payloads = [
        None,
        {},
        ["RP-09"],
        [dict(base_busy_unit, release_eta_min=-0.1)],
        [dict(base_busy_unit, release_eta_min="22.0")],
        [dict(base_busy_unit, incident_cell_id=-1)],
        [dict(base_busy_unit, incident_cell_id=1.5)],
        [dict(base_busy_unit, unit_id=123)],
        [dict(base_busy_unit, unit_type=None)],
        [dict(base_busy_unit, prior_pb_id=0)],
        [dict(base_busy_unit, extra_field="unexpected")],
    ]
    for payload in invalid_busy_payloads:
        bad_req = copy.deepcopy(PLAN_REQUEST_EXAMPLE)
        bad_req["busy_units"] = payload
        with pytest.raises(ValidationError):
            validator.validate(bad_req)

    # Negative: invalid demographic field via inline instance $ref
    bad_inline_req = copy.deepcopy(inline_req)
    bad_inline_req["instance"]["microzones"][0]["pop_age_norm"] = 1.5
    with pytest.raises(ValidationError):
        validator.validate(bad_inline_req)


def test_instance_time_of_day_positive_validation() -> None:
    validator = make_validator("instance.v1.schema.json")

    # Positive: metadata.default_time_window accepts string, null, or omission
    for default_tw in ("evening_rush", None):
        inst = copy.deepcopy(INSTANCE_EXAMPLE)
        inst["metadata"]["default_time_window"] = default_tw
        validator.validate(inst)

    # Positive: boundary hours, all day_type values, empty/partial overrides, edge congestion
    inst = copy.deepcopy(INSTANCE_EXAMPLE)
    inst["time_windows"] = [
        {
            "id": "all_day",
            "label": "Full 24h Window",
            "start_hour": 0,
            "end_hour": 24,
            "day_type": "all",
            "car_travel_multiplier": 0.01,
            "moto_travel_multiplier": 0.01,
        },
        {
            "id": "weekend_late",
            "label": "Weekend Late Shift",
            "start_hour": 23,
            "end_hour": 0,
            "day_type": "weekend",
            "car_travel_multiplier": 1.0,
            "moto_travel_multiplier": 0.95,
        },
        {
            "id": "weekday_peak",
            "label": "Weekday Peak",
            "start_hour": 7,
            "end_hour": 10,
            "day_type": "weekday",
            "car_travel_multiplier": 1.75,
            "moto_travel_multiplier": 1.25,
        },
    ]
    inst["microzones"][0]["by_time_window"] = {
        "all_day": {"weighted_crimes": 0.0, "circulation_poi_norm": 0.0},
        "weekend_late": {"circulation_poi_norm": 1.0, "zone_tier": "HighArmedRisk"},
        "weekday_peak": {"zone_tier": "RegularUrban"},
        "empty_override": {},
    }
    inst["travel_pb_to_cell"][0]["congestion_by_window"] = {
        "all_day": 1.0,
        "weekday_peak": 1.65,
        "weekend_late": 0.8,
    }
    inst["travel_pb_to_pb"][0]["congestion_by_window"] = {
        "all_day": 1.0,
        "weekday_peak": 1.45,
    }
    validator.validate(inst)

    # Positive: empty time_windows and empty maps
    empty_tw = copy.deepcopy(INSTANCE_EXAMPLE)
    empty_tw["metadata"]["default_time_window"] = None
    empty_tw["time_windows"] = []
    empty_tw["microzones"][0]["by_time_window"] = {}
    empty_tw["travel_pb_to_cell"][0]["congestion_by_window"] = {}
    empty_tw["travel_pb_to_pb"][0]["congestion_by_window"] = {}
    validator.validate(empty_tw)


def test_instance_time_of_day_negative_validation() -> None:
    validator = make_validator("instance.v1.schema.json")
    base_tw = copy.deepcopy(INSTANCE_EXAMPLE["time_windows"][0])

    # Negative: metadata.default_time_window wrong type
    for bad_default in (123, True, []):
        bad_inst = copy.deepcopy(INSTANCE_EXAMPLE)
        bad_inst["metadata"]["default_time_window"] = bad_default
        with pytest.raises(ValidationError):
            validator.validate(bad_inst)

    # Negative: time_windows missing required fields
    for req_field in (
        "id",
        "label",
        "start_hour",
        "end_hour",
        "day_type",
        "car_travel_multiplier",
        "moto_travel_multiplier",
    ):
        bad_tw = copy.deepcopy(base_tw)
        bad_tw.pop(req_field)
        bad_inst = copy.deepcopy(INSTANCE_EXAMPLE)
        bad_inst["time_windows"] = [bad_tw]
        with pytest.raises(ValidationError):
            validator.validate(bad_inst)

    # Negative: time_windows invalid field values, types, and extra properties
    invalid_tw_entries = [
        dict(base_tw, day_type="holiday"),
        dict(base_tw, day_type=None),
        dict(base_tw, start_hour=-1),
        dict(base_tw, start_hour=24),
        dict(base_tw, start_hour=6.5),
        dict(base_tw, start_hour="6"),
        dict(base_tw, start_hour=True),
        dict(base_tw, end_hour=-1),
        dict(base_tw, end_hour=25),
        dict(base_tw, end_hour=10.5),
        dict(base_tw, end_hour="10"),
        dict(base_tw, end_hour=False),
        dict(base_tw, car_travel_multiplier=0),
        dict(base_tw, car_travel_multiplier=0.0),
        dict(base_tw, car_travel_multiplier=-0.5),
        dict(base_tw, car_travel_multiplier="1.3"),
        dict(base_tw, moto_travel_multiplier=0),
        dict(base_tw, moto_travel_multiplier=0.0),
        dict(base_tw, moto_travel_multiplier=-1.1),
        dict(base_tw, moto_travel_multiplier=None),
        dict(base_tw, id=123),
        dict(base_tw, label=None),
        dict(base_tw, extra_field="unexpected"),
    ]
    for bad_tw in invalid_tw_entries:
        bad_inst = copy.deepcopy(INSTANCE_EXAMPLE)
        bad_inst["time_windows"] = [bad_tw]
        with pytest.raises(ValidationError):
            validator.validate(bad_inst)

    # Negative: microzones[].by_time_window invalid entries
    invalid_by_tw = [
        {"evening_rush": {"zone_tier": "ForbiddenZone"}},
        {"evening_rush": {"zone_tier": None}},
        {"evening_rush": {"zone_tier": 123}},
        {"evening_rush": {"weighted_crimes": -0.01}},
        {"evening_rush": {"weighted_crimes": "11.2"}},
        {"evening_rush": {"circulation_poi_norm": -0.01}},
        {"evening_rush": {"circulation_poi_norm": 1.01}},
        {"evening_rush": {"circulation_poi_norm": "0.9"}},
        {"evening_rush": {"weighted_crimes": 10.0, "extra_field": 1}},
        {"evening_rush": "not_an_object"},
        ["evening_rush"],
    ]
    for bad_map in invalid_by_tw:
        bad_inst = copy.deepcopy(INSTANCE_EXAMPLE)
        bad_inst["microzones"][0]["by_time_window"] = bad_map
        with pytest.raises(ValidationError):
            validator.validate(bad_inst)

    # Negative: travel_pb_to_cell / travel_pb_to_pb congestion_by_window invalid values
    invalid_congestion_maps = [
        {"evening_rush": 0},
        {"evening_rush": 0.0},
        {"evening_rush": -0.5},
        {"evening_rush": "1.55"},
        {"evening_rush": None},
        {"evening_rush": True},
        [1.55],
    ]
    for section in ("travel_pb_to_cell", "travel_pb_to_pb"):
        for bad_congestion in invalid_congestion_maps:
            bad_inst = copy.deepcopy(INSTANCE_EXAMPLE)
            bad_inst[section][0]["congestion_by_window"] = bad_congestion
            with pytest.raises(ValidationError):
                validator.validate(bad_inst)


@pytest.mark.parametrize(
    ("schema_name", "base_payload"),
    [
        ("plan_request.v1.schema.json", PLAN_REQUEST_EXAMPLE),
        ("rebalance_request.v1.schema.json", REBALANCE_REQUEST_EXAMPLE),
    ],
)
def test_requests_time_of_day_validation(schema_name: str, base_payload: dict) -> None:
    validator = make_validator(schema_name)

    # Positive: time_window string, hour_of_day boundaries (0..23), and inline time-aware instance
    for patch in [
        {"time_window": "late_night"},
        {"hour_of_day": 0},
        {"hour_of_day": 18},
        {"hour_of_day": 23},
        {"time_window": "evening_rush", "hour_of_day": 18},
    ]:
        req = strip_time_of_day_fields(request=base_payload)
        req.update(patch)
        validator.validate(req)

    inline_inst = copy.deepcopy(INSTANCE_EXAMPLE)
    inline_inst["travel_pb_to_cell"][0]["congestion_by_window"] = {"evening_rush": 1.6}
    inline_inst["travel_pb_to_pb"][0]["congestion_by_window"] = {"evening_rush": 1.5}
    inline_req = copy.deepcopy(base_payload)
    inline_req.pop("instance_ref")
    inline_req["instance"] = inline_inst
    validator.validate(inline_req)

    # Negative: out-of-range hour_of_day, wrong types for hour_of_day / time_window
    invalid_patches = [
        {"hour_of_day": -1},
        {"hour_of_day": 24},
        {"hour_of_day": 12.5},
        {"hour_of_day": "18"},
        {"hour_of_day": True},
        {"hour_of_day": None},
        {"time_window": 123},
        {"time_window": None},
        {"time_window": True},
    ]
    for patch in invalid_patches:
        bad_req = strip_time_of_day_fields(request=base_payload)
        bad_req.update(patch)
        with pytest.raises(ValidationError):
            validator.validate(bad_req)

    # Negative: invalid time-of-day field inside inline instance $ref
    bad_inline = copy.deepcopy(inline_req)
    bad_inline["instance"]["time_windows"][0]["start_hour"] = 24
    with pytest.raises(ValidationError):
        validator.validate(bad_inline)


@pytest.mark.parametrize(
    ("schema_name", "base_payload"),
    [
        ("plan_response.v1.schema.json", PLAN_RESPONSE_EXAMPLE),
        ("rebalance_response.v1.schema.json", REBALANCE_RESPONSE_EXAMPLE),
    ],
)
def test_responses_time_of_day_validation(schema_name: str, base_payload: dict) -> None:
    validator = make_validator(schema_name)

    # Positive: string window ID, null (unscaled baseline), or omitted
    for tw_value in ("evening_rush", None):
        res = copy.deepcopy(base_payload)
        res["meta"]["time_window"] = tw_value
        validator.validate(res)

    res_omitted = copy.deepcopy(base_payload)
    res_omitted["meta"].pop("time_window")
    validator.validate(res_omitted)

    # Negative: wrong type for meta.time_window
    for bad_tw in (123, True, [], {}):
        bad_res = copy.deepcopy(base_payload)
        bad_res["meta"]["time_window"] = bad_tw
        with pytest.raises(ValidationError):
            validator.validate(bad_res)
