"""Cross-tier contract smoke checks and JSON schema validation against specs/06 examples.
"""

import copy
import json
from pathlib import Path

import pytest
from jsonschema import Draft202012Validator, ValidationError
from referencing import Registry, Resource

SCHEMAS_DIR = Path(__file__).resolve().parent.parent / "schemas"

INSTANCE_EXAMPLE = {
    "schema": 1,
    "metadata": {
        "instance_id": "sao-paulo-night-shift-v1",
        "region_name": "sao-paulo",
        "data_source": "ssp_sp+geosampa+osm",
        "synthetic_fallback_used": False,
        "demand_epsilon_base": 0.05
    },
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
            "available_units": 14
        },
        {
            "unit_type": "MotoPatrol",
            "unit_cost": 0.65,
            "p_max": 0.85,
            "tau_sla_min": 4.0,
            "kappa": 1.1,
            "t_cutoff_min": 10.0,
            "allowed_zone_tiers": ["RegularUrban", "RestrictedRoad"],
            "high_risk_min_paired": None
        },
        {
            "unit_type": "TacticalUnit",
            "unit_cost": 2.2,
            "p_max": 0.92,
            "tau_sla_min": 6.0,
            "kappa": 0.9,
            "t_cutoff_min": 14.0,
            "allowed_zone_tiers": ["RegularUrban", "RestrictedRoad", "HighArmedRisk"],
            "high_risk_min_paired": 2
        }
    ],
    "regions": [
        { "region_id": "dp_001_se", "name": "01º DP - Sé", "coverage_floor": 0.60, "max_response_min": 6.0, "max_units": 8 }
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
            "circulation_poi_norm": 0.96,
            "vulnerability_norm": 0.58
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
            "max_units": 2
        }
    ],
    "travel_pb_to_cell": [
        { "pb_id": 0, "cell_id": 0, "car_minutes": 1.4, "moto_minutes": 1.1, "perimeter_factor": 1.0 }
    ],
    "travel_pb_to_pb": [
        { "from_pb_id": 0, "to_pb_id": 1, "car_minutes": 3.2, "moto_minutes": 2.4 }
    ]
}

PLAN_REQUEST_EXAMPLE = {
    "schema": 1,
    "instance_ref": "sao-paulo-night-shift-v1",
    "preset": "balanced",
    "p_max": 30,
    "fleet_pool": {
        "StandardPatrol": 20,
        "MotoPatrol": 6,
        "TacticalUnit": 4
    },
    "sla": {
        "min_coverage_pct": 85.0,
        "max_mean_response_min": 5.0,
        "elbow_min_marginal_gain_pct": 0.8
    },
    "solver": {
        "algo": "ils",
        "seed": 1,
        "budget_ms": 80
    }
}

PLAN_RESPONSE_EXAMPLE = {
    "schema": 1,
    "recommended_p": 18,
    "recommendation_basis": "sla_target_met",
    "elbow_p": 19,
    "summary_banner": "Recommended optimal fleet for this shift: 18 units (covers 86.2% of weighted risk at 4.7 min mean response; above 19 units, marginal gain drops below 0.8% per unit).",
    "sizing_curve": [
        {
            "p": 1,
            "pct_risk_covered": 14.8,
            "marginal_risk_gain_pct": 14.8,
            "mean_response_time_min": 11.9,
            "worst_region_coverage_pct": 0.0,
            "equity_floors_met": False,
            "sla_met": False
        }
    ],
    "recommended_allocation": {
        "p": 18,
        "assignments": [
            { "unit_id": "RP-01", "unit_type": "StandardPatrol", "pb_id": 0 },
            { "unit_id": "TAT-01", "unit_type": "TacticalUnit", "pb_id": 14 },
            { "unit_id": "TAT-02", "unit_type": "TacticalUnit", "pb_id": 14 }
        ],
        "per_region": [
            { "region_id": "dp_001_se", "coverage_pct": 89.4, "floor_pct": 60.0, "mean_response_min": 3.8, "floor_met": True }
        ]
    },
    "meta": { "algo": "ils", "seed": 1, "elapsed_ms": 42 }
}

REBALANCE_REQUEST_EXAMPLE = {
    "schema": 1,
    "instance_ref": "sao-paulo-night-shift-v1",
    "preset": "balanced",
    "units": [
        { "unit_id": "RP-01", "unit_type": "StandardPatrol", "state": "BusyOnIncident", "incident_cell_id": 412, "release_eta_min": 25.0, "prior_pb_id": 0 },
        { "unit_id": "RP-02", "unit_type": "StandardPatrol", "state": "Available", "current_pb_id": 7 },
        { "unit_id": "MOTO-01", "unit_type": "MotoPatrol", "state": "Available", "current_pb_id": 11 }
    ],
    "overrides": None,
    "solver": { "seed": 1, "budget_ms": 15 }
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
            "transit_minutes": 4.3,
            "reason": "Backfills high-exposure gap opened in 01º DP - Sé"
        }
    ],
    "metrics": {
        "pre_incident_coverage_pct": 86.2,
        "degraded_coverage_pct": 78.9,
        "post_rebalance_coverage_pct": 84.1,
        "hole_recovered_pct": 71.2,
        "units_moved": 1,
        "total_transit_minutes": 4.3
    },
    "meta": { "seed": 1, "elapsed_ms": 2 }
}


def load_schema(name: str) -> dict:
    return json.loads((SCHEMAS_DIR / name).read_text())


def get_registry() -> Registry:
    instance_doc = load_schema("instance.v1.schema.json")
    resource = Resource.from_contents(instance_doc)
    return Registry().with_resource("instance.v1.schema.json", resource)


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
        doc = json.loads(path.read_text())
        assert doc.get("$schema") == "https://json-schema.org/draft/2020-12/schema"
        assert doc.get("$id")
        assert doc["properties"]["schema"]["const"] == 1

        validator = Draft202012Validator(Draft202012Validator.META_SCHEMA, registry=registry)
        validator.validate(doc)


def test_canonical_examples_validation() -> None:
    registry = get_registry()

    instance_schema = load_schema("instance.v1.schema.json")
    Draft202012Validator(instance_schema, registry=registry).validate(INSTANCE_EXAMPLE)

    plan_req_schema = load_schema("plan_request.v1.schema.json")
    Draft202012Validator(plan_req_schema, registry=registry).validate(PLAN_REQUEST_EXAMPLE)

    plan_res_schema = load_schema("plan_response.v1.schema.json")
    Draft202012Validator(plan_res_schema, registry=registry).validate(PLAN_RESPONSE_EXAMPLE)

    reb_req_schema = load_schema("rebalance_request.v1.schema.json")
    Draft202012Validator(reb_req_schema, registry=registry).validate(REBALANCE_REQUEST_EXAMPLE)

    reb_res_schema = load_schema("rebalance_response.v1.schema.json")
    Draft202012Validator(reb_res_schema, registry=registry).validate(REBALANCE_RESPONSE_EXAMPLE)


def test_negative_validations() -> None:
    registry = get_registry()
    plan_req_schema = load_schema("plan_request.v1.schema.json")
    validator = Draft202012Validator(plan_req_schema, registry=registry)

    # 1. Wrong schema version
    bad_schema = dict(PLAN_REQUEST_EXAMPLE, schema=2)
    with pytest.raises(ValidationError):
        validator.validate(bad_schema)

    # 2. Unknown extra field (additionalProperties: false)
    bad_extra = dict(PLAN_REQUEST_EXAMPLE, unknown_field="foo")
    with pytest.raises(ValidationError):
        validator.validate(bad_extra)

    # 3. Invalid instance (missing required metadata)
    instance_schema = load_schema("instance.v1.schema.json")
    inst_validator = Draft202012Validator(instance_schema, registry=registry)
    bad_instance = dict(INSTANCE_EXAMPLE)
    bad_instance.pop("metadata")
    with pytest.raises(ValidationError):
        inst_validator.validate(bad_instance)


def test_instance_demographic_fields_validation() -> None:
    registry = get_registry()
    validator = Draft202012Validator(load_schema("instance.v1.schema.json"), registry=registry)

    # Positive: populated optional demographic fields (typical and boundary values)
    for pop_density, pop_age_index, pop_age_norm in [
        (12450.0, 0.48, 0.48),
        (0.0, 0.0, 0.0),
        (5000.0, 1.0, 1.0),
    ]:
        inst = copy.deepcopy(INSTANCE_EXAMPLE)
        inst["regions"][0]["pop_density"] = pop_density
        inst["regions"][0]["pop_age_index"] = pop_age_index
        inst["microzones"][0]["pop_age_norm"] = pop_age_norm
        validator.validate(inst)

    # Positive: partial optional demographic fields
    partial_region_only = copy.deepcopy(INSTANCE_EXAMPLE)
    partial_region_only["regions"][0]["pop_density"] = 8200.5
    validator.validate(partial_region_only)

    partial_microzone_only = copy.deepcopy(INSTANCE_EXAMPLE)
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
        bad_inst = copy.deepcopy(INSTANCE_EXAMPLE)
        bad_inst[section][0][field] = bad_value
        with pytest.raises(ValidationError):
            validator.validate(bad_inst)


def test_plan_request_busy_units_validation() -> None:
    registry = get_registry()
    validator = Draft202012Validator(load_schema("plan_request.v1.schema.json"), registry=registry)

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

    inline_inst = copy.deepcopy(INSTANCE_EXAMPLE)
    inline_inst["regions"][0]["pop_density"] = 12450.0
    inline_inst["regions"][0]["pop_age_index"] = 0.48
    inline_inst["microzones"][0]["pop_age_norm"] = 0.48
    inline_req = copy.deepcopy(PLAN_REQUEST_EXAMPLE)
    inline_req.pop("instance_ref")
    inline_req["instance"] = inline_inst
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
