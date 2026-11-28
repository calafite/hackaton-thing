"""Static configuration: unit catalog, severity weights, zone-tier overlays
and pipeline constants. Values follow specs/02, 03 and 06; anything tuned for
the demo is marked as such.
"""

from __future__ import annotations

H3_RESOLUTION = 9
MUNICIPALITY = "S.PAULO"
IBGE_SP_CAPITAL = 3550308

# São Paulo capital bounding box (delegacia polygons clip to this).
SP_BBOX = {"lat_min": -23.82, "lat_max": -23.35, "lon_min": -46.83, "lon_max": -46.35}

# Severity weight theta_k per NATUREZA_APURADA. Violent/confrontational
# natures dominate furto-typed property crime; culposo traffic offences are
# near-zero since preventive patrol barely deters them.
SEVERITY_WEIGHTS: dict[str, float] = {
    "LATROCÍNIO": 10.0,
    "HOMICÍDIO DOLOSO": 9.0,
    "LESÃO CORPORAL SEGUIDA DE MORTE": 7.0,
    "ESTUPRO": 7.0,
    "ESTUPRO DE VULNERÁVEL": 7.0,
    "EXTORSÃO MEDIANTE SEQUESTRO": 7.0,
    "TENTATIVA DE HOMICÍDIO": 6.0,
    "ROUBO - OUTROS": 5.0,
    "ROUBO DE VEÍCULO": 5.0,
    "ROUBO DE CARGA": 4.0,
    "PORTE DE ARMA": 3.5,
    "LESÃO CORPORAL DOLOSA": 3.0,
    "TRÁFICO DE ENTORPECENTES": 3.0,
    "PORTE DE ENTORPECENTES": 1.5,
    "APREENSÃO DE ENTORPECENTES": 1.5,
    "FURTO - OUTROS": 1.0,
    "FURTO DE VEÍCULO": 1.0,
    "FURTO DE CARGA": 1.0,
    "HOMICÍDIO CULPOSO POR ACIDENTE DE TRÂNSITO": 0.5,
    "HOMICÍDIO CULPOSO OUTROS": 0.5,
    "LESÃO CORPORAL CULPOSA POR ACIDENTE DE TRÂNSITO": 0.5,
    "LESÃO CORPORAL CULPOSA - OUTRAS": 0.5,
    "HOMICÍDIO DOLOSO POR ACIDENTE DE TRÂNSITO": 0.5,
}
DEFAULT_SEVERITY = 1.0

# Shift windows over DESC_PERIODO. ~59% of rows have no period — shift-filtered
# instances lose those rows (documented limitation).
SHIFT_PERIODS: dict[str, list[str]] = {
    "day": ["Pela manhã", "A tarde"],
    "night": ["A noite", "De madrugada"],
}

# DESCR_TIPOLOCAL values used as ambient-circulation proxy: places whose
# incident count tracks pedestrian/commercial presence rather than residence.
CIRCULATION_TIPOLOCAIS = {
    "Terminal/Estação",
    "Comércio e Serviços",
    "Shopping Center",
    "Centro Comercial/Empresarial",
    "Restaurante e Afins",
    "Estabelecimento Bancário",
    "Lazer e Recreação",
}

# Cell is flagged HighArmedRisk when favela/clandestine-typed incidents make
# up at least this share of its incidents and at least FAVELA_MIN_INCIDENTS
# incidents were recorded there.
FAVELA_TIPOLOCAIS = {"Favela", "Local Clandestino/Ilegal"}
FAVELA_MIN_INCIDENTS = 8
FAVELA_MIN_SHARE = 0.35

# Approximate public-security intelligence overlay: axis-aligned boxes
# ((lat_min, lat_max), (lon_min, lon_max)) around well-known high-risk
# enclaves. APPROXIMATE demo layer — replace with the official layer when
# available.
ENCLAVE_BOXES: list[dict] = [
    {"name": "paraisopolis", "lat": (-23.624, -23.600), "lon": (-46.734, -46.712)},
    {"name": "heliopolis", "lat": (-23.650, -23.610), "lon": (-46.600, -46.570)},
    {"name": "brasilandia", "lat": (-23.490, -23.455), "lon": (-46.730, -46.695)},
]
ENCLAVE_PERIMETER_M = 300.0

# Coverage reach per unit type. tau_sla_min is the travel time at which coverage
# halves and t_cutoff_min where it is cut to zero. With the fallback routing
# (30 km/h, 1.3 detour => ~0.38 km of straight line per car minute; motos 25%
# faster) these give a useful reach of about 0.8 km (1.0 km tactical) and a hard
# limit of about 2.5 km. kappa is scaled so the curve keeps its shape.
UNIT_CATALOG: list[dict] = [
    {
        "unit_type": "StandardPatrol",
        "unit_cost": 1.0,
        "p_max": 0.88,
        "tau_sla_min": 2.1,
        "kappa": 2.4,
        "t_cutoff_min": 6.5,
        "allowed_zone_tiers": ["RegularUrban"],
        "high_risk_min_paired": None,
    },
    {
        "unit_type": "MotoPatrol",
        "unit_cost": 0.65,
        "p_max": 0.85,
        "tau_sla_min": 1.7,
        "kappa": 2.6,
        "t_cutoff_min": 5.2,
        "allowed_zone_tiers": ["RegularUrban", "RestrictedRoad"],
        "high_risk_min_paired": None,
    },
    {
        "unit_type": "TacticalUnit",
        "unit_cost": 2.2,
        "p_max": 0.92,
        "tau_sla_min": 2.5,
        "kappa": 2.2,
        "t_cutoff_min": 7.0,
        "allowed_zone_tiers": ["RegularUrban", "RestrictedRoad", "HighArmedRisk"],
        "high_risk_min_paired": 2,
    },
]

# Vehicles that exist per unit type (emitted as unit_catalog[].available_units).
# ASSUMED planning figures (70/20/10 mix) — replace with the real shift roster.
FLEET_COUNTS: dict[str, int] = {"StandardPatrol": 84, "MotoPatrol": 24, "TacticalUnit": 12}
FLEET_COUNTS_SMALL: dict[str, int] = {"StandardPatrol": 14, "MotoPatrol": 4, "TacticalUnit": 2}


def unit_catalog(fleet: dict[str, int] | None = None) -> list[dict]:
    """Catalog with per-type fleet counts; types missing from `fleet` get 0."""
    fleet = FLEET_COUNTS if fleet is None else fleet
    return [{**u, "available_units": int(fleet.get(u["unit_type"], 0))} for u in UNIT_CATALOG]


# Fallback routing (no OSM graph): haversine_km * CIRCULARITY / speed.
CIRCULARITY = 1.3
CAR_SPEED_KMH = 30.0
MOTO_TIME_FACTOR = 0.80
PB_SPACING_KM = 1.4
PB_TO_PB_NEIGHBORS = 24
PB_TO_PB_CAP_MIN = 15.0
# The solver widens each vehicle's reach when the fleet is smaller than
# REFERENCE_FLEET_SIZE (reach scale = sqrt(reference / fleet), capped at
# REACH_SCALE_MAX), so travel pairs must extend to the widest scaled cutoff.
REFERENCE_FLEET_SIZE = 3000  # fleet at which the catalog reach applies (order of São Paulo's real fleet)
REACH_SCALE_MAX = 2.0
TRAVEL_CUTOFF_MIN = 7.0 * REACH_SCALE_MAX  # max t_cutoff_min across the catalog x widest scale

# Vehicles a base point may host, by the demand it serves: quantile cut points of
# local demand (crime x population density within STACK_RADIUS_MIN) -> max_units.
STACK_RADIUS_MIN = 2.1
STACK_QUANTILES: list[tuple[float, int]] = [(0.5, 2), (0.8, 3), (1.0, 4)]
GAMMA_PERIMETER = 0.35

REGION_COVERAGE_FLOOR = 0.60
REGION_MAX_RESPONSE_MIN = 6.0
DEMAND_EPSILON_BASE = 0.05
