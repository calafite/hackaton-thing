// Types mirroring schemas/*.v1.schema.json — the cross-tier contract.

export interface Metadata {
  instance_id: string;
  region_name: string;
  data_source: string;
  synthetic_fallback_used: boolean;
  demand_epsilon_base: number;
  reference_fleet_size?: number;
  default_time_window?: string | null;
}

export interface UnitSpec {
  unit_type: string;
  unit_cost: number;
  p_max: number;
  tau_sla_min: number;
  kappa: number;
  t_cutoff_min: number;
  allowed_zone_tiers: string[];
  high_risk_min_paired: number | null;
  available_units?: number;
}

export interface Region {
  region_id: string;
  name: string;
  coverage_floor: number;
  max_response_min: number;
  max_units: number;
  pop_density?: number;
  pop_age_index?: number;
}

export interface Microzone {
  cell_id: number;
  h3_index?: string;
  lat: number;
  lon: number;
  region_id: string;
  zone_tier: string;
  weighted_crimes: number;
  pop_density_norm: number;
  pop_age_norm?: number;
  circulation_poi_norm: number;
  vulnerability_norm: number;
}

export interface BasePoint {
  pb_id: number;
  external_id: string;
  name: string;
  lat: number;
  lon: number;
  region_id: string;
  zone_tier: string;
  is_perimeter_access: boolean;
  allowed_unit_types: string[];
  min_paired_units: number;
  max_units: number;
}

export interface TravelPair {
  pb_id: number;
  cell_id: number;
  car_minutes: number;
  moto_minutes: number;
  perimeter_factor: number;
}

export interface PbPbPair {
  from_pb_id: number;
  to_pb_id: number;
  car_minutes: number;
  moto_minutes: number;
}

export interface Instance {
  schema: number;
  metadata: Metadata;
  unit_catalog: UnitSpec[];
  regions: Region[];
  microzones: Microzone[];
  base_points: BasePoint[];
  travel_pb_to_cell: TravelPair[];
  travel_pb_to_pb: PbPbPair[];
}

export interface BusyUnit {
  unit_id: string;
  unit_type: string;
  incident_cell_id: number;
  release_eta_min: number;
}

export interface SlaOpts {
  min_coverage_pct?: number;
  max_mean_response_min?: number;
  elbow_min_marginal_gain_pct?: number;
}

export interface PlanRequest {
  schema: 1;
  instance_ref?: string;
  instance?: Instance;
  preset?: string;
  overrides?: Record<string, unknown> | null;
  p_max: number;
  fleet_pool?: Record<string, number>;
  busy_units?: BusyUnit[];
  sla?: SlaOpts;
  solver?: { algo?: string; seed?: number; budget_ms?: number };
}

export interface SizingPoint {
  p: number;
  pct_risk_covered: number;
  marginal_risk_gain_pct: number;
  mean_response_time_min: number;
  worst_region_coverage_pct: number;
  equity_floors_met: boolean;
  sla_met: boolean;
}

export interface Assignment {
  unit_id: string;
  unit_type: string;
  pb_id: number;
}

export interface RegionStats {
  region_id: string;
  coverage_pct: number;
  floor_pct: number;
  mean_response_min: number;
  floor_met: boolean;
}

export interface PlanResponse {
  schema: number;
  recommended_p: number;
  recommendation_basis: string;
  elbow_p: number;
  summary_banner: string;
  sizing_curve: SizingPoint[];
  recommended_allocation: {
    p: number;
    assignments: Assignment[];
    per_region: RegionStats[];
  };
  meta: { algo: string; seed: number; elapsed_ms: number; [k: string]: unknown };
}

// Client-side per-cell coverage computed from the allocation for the map.
export interface CellCoverage {
  cell_id: number;
  coverage: number; // 1 - prod(1 - p_ij) over assigned units
  best_pb_id: number | null; // argmax contributor (drawn as the "route")
  best_minutes: number | null;
}
