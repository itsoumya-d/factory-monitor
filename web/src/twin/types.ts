/**
 * What the engine sends, as far as the screen uses it. The Rust types are in
 * crates/site-scan, crates/robot-planner and crates/robot-programs. The engine may
 * send more fields than these; they are ignored.
 *
 * World frame: metres, x and y on the floor, z up.
 */

export type P2 = [number, number];
export type P3 = [number, number, number];

export type StationKind =
  | "machine"
  | "wet_machine"
  | "conveyor"
  | "tank"
  | "storage"
  | "pallet_spot"
  | "office"
  | "unlabelled";

export interface Rect {
  min: P2;
  max: P2;
}

/** `half` is half of (length, width), and `yaw` turns the length axis from +x. */
export interface Obb {
  center: P2;
  half: P2;
  yaw: number;
}

export interface Station {
  id: string;
  label: string;
  kind: StationKind;
  footprint: Obb;
  height_m: number;
  work_height_m: number | null;
  stage: number | null;
}

export interface Door {
  id: string;
  a: P2;
  b: P2;
  height_m: number | null;
  is_exit: boolean;
}

export interface Gap {
  id: string;
  between: [string, string];
  a: P2;
  b: P2;
  width_m: number;
}

export type Provenance =
  | { kind: "simulated"; scene: string }
  | { kind: "camera_model"; model: string }
  | { kind: "range_sensor"; sensor: string }
  | { kind: "imported"; source: string };

export interface LayoutView {
  site: string;
  provenance: Provenance;
  bounds: Rect;
  ceiling_m: number | null;
  stations: Station[];
  doors: Door[];
  gaps: Gap[];
  cell_m: number;
  /** Floor that no camera saw, as strips `[x0, y, x1]`, one grid row high. */
  unknown_strips: P3[];
  unknown_share: number;
}

export type MeasureKind =
  | "room_length"
  | "room_width"
  | "ceiling_height"
  | "station_length"
  | "station_width"
  | "station_height"
  | "gap_width"
  | "door_width"
  | "reference";

export type MeasureStatus =
  | { state: "proposed" }
  | { state: "confirmed" }
  | { state: "corrected"; scan_value_m: number }
  | { state: "rescaled"; scan_value_m: number };

export interface Measurement {
  id: string;
  kind: MeasureKind;
  subject: string;
  label: string;
  value_m: number;
  sigma_m: number;
  line: [P3, P3];
  status: MeasureStatus;
}

export interface Question {
  measurement_id: string;
  prompt: string;
  why: string;
  urgency: number;
}

export interface Load {
  mass_kg: number;
  size_m: P3;
}

export type JobKind =
  | { kind: "move"; from: string; to: string; load: Load; trips_per_h: number }
  | {
      kind: "palletise";
      pick_station: string;
      pallet_station: string;
      item: Load;
      items_per_min: number;
      pallet_m: P2;
      stack_height_m: number;
    }
  | { kind: "tend"; station: string; item: Load; cycles_per_h: number }
  | { kind: "inspect"; station: string; checks_per_h: number }
  | { kind: "clean_floor"; area_m2: number; times_per_day: number }
  | { kind: "human_only"; reason: string };

export interface Job {
  id: string;
  label: string;
  kind: JobKind;
  labour_min_per_shift: number;
}

export interface SiteBrief {
  site: string;
  shift_h: number;
  shifts_per_day: number;
  people_share_aisles: boolean;
  floor_slope_pct: number;
  access_points: P3[];
  jobs: Job[];
}

export interface RobotSpec {
  id: string;
  maker: string;
  model: string;
  class: string;
  payload_kg: number | null;
  reach_mm: number | null;
  robot_mass_kg: number | null;
  footprint_l_mm: number | null;
  footprint_w_mm: number | null;
  height_mm: number | null;
  battery_wh: number | null;
  source_url: string | null;
}

export type Verdict = "pass" | "fail" | "unknown";

export interface Check {
  name: string;
  verdict: Verdict;
  need: number;
  have: number | null;
  unit: string;
  why: string;
}

export interface Candidate {
  robot_id: string;
  name: string;
  checks: Check[];
  verdict: Verdict;
  units: number | null;
}

export interface Route {
  from: string;
  to: string;
  points: P2[];
  length_m: number;
  min_width_m: number;
  narrowest_gap: string | null;
}

export interface Effort {
  grip_force_n: number | null;
  traction_force_n: number | null;
  peak_joint_torque_nm: number | null;
  peak_power_w: number;
  average_power_w: number;
  energy_per_shift_wh: number;
}

export interface ChargerSite {
  id: string;
  position: P2;
  /** Direction a docked robot faces: into the wall. */
  yaw: number;
  serves: string[];
  detour_m: number;
  why: string[];
}

export type Shape =
  | { shape: "box"; size: P3 }
  | { shape: "cylinder"; radius: number; length: number };

export type VisualRole = "frame" | "drive" | "arm" | "gripper" | "sensor" | "battery";

export interface Visual {
  shape: Shape;
  at: P3;
  rpy?: P3;
  role: string;
}

export interface Joint {
  name: string;
  parent: string;
  child: string;
  kind: "fixed" | "prismatic" | "revolute";
  axis: P3;
  origin: P3;
  lower: number;
  upper: number;
  effort: number;
  velocity: number;
  motor_w: number;
}

export interface Link {
  name: string;
  mass_kg: number;
  com: P3;
  visuals: Visual[];
}

export interface RobotConcept {
  id: string;
  name: string;
  job_id: string;
  links: Link[];
  joints: Joint[];
  mobile: boolean;
  base?: P3 | null;
  total_mass_kg: number;
  payload_kg: number;
  reach_m: number;
  height_range_m: P2;
  envelope_m: P3;
  battery_wh: number | null;
  tip_over_factor: number;
  effort: Effort;
  reasons: string[];
}

export interface Assignment {
  job_id: string;
  candidates: Candidate[];
  chosen: string | null;
  base?: P3 | null;
  units: number;
  route: Route | null;
  effort: Effort | null;
  concept: RobotConcept | null;
  automatable: number;
  note: string;
}

export interface HumanTask {
  label: string;
  reason: string;
  labour_min_per_shift: number;
}

export interface Proposal {
  site: string;
  assignments: Assignment[];
  chargers: ChargerSite[];
  automated_share: number;
  stays_human: HumanTask[];
  connected_load_w: number;
  assumptions: { name: string; value: string; source: string }[];
  warnings: string[];
}

export type Step =
  | { do: "go_to"; station: string; max_speed_m_s?: number | null }
  | { do: "load"; seconds: number }
  | { do: "unload"; seconds: number }
  | { do: "pick"; station: string; height_m: number }
  | { do: "place_on_pallet"; station: string }
  | { do: "place_at"; station: string; height_m: number }
  | { do: "wait_for"; signal: string; timeout_s: number }
  | { do: "wait"; seconds: number };

export interface Plan {
  id: string;
  job_id: string;
  robot_id: string;
  units: number;
  steps: Step[];
  charge_below?: number | null;
  charge_until?: number | null;
}

export interface Finding {
  severity: "warning" | "error";
  step: number | null;
  code: string;
  message: string;
}

export interface SimReport {
  simulated_s: number;
  collisions: number;
  protective_stops: number;
  closest_person_m: number | null;
  trips_done: number;
  items_produced: number;
  items_stacked: number;
  pallets_finished: number;
  worst_backlog: number;
  lowest_battery: number | null;
  charge_visits: number;
  utilisation: number[];
  kept_up: boolean;
  findings: Finding[];
}

export interface TrackFrame {
  t_s: number;
  /** x, y, yaw, battery 0..1, load on board 0/1, state code. */
  mobiles: number[][];
  /** Joint values, then 1 when holding an item. */
  arms: number[][];
  people: P2[];
  pallets: number[];
}

/** Codes of `sim::RobotState`. */
export const ROBOT_STATE = {
  idle: 0,
  driving: 1,
  loading: 2,
  stoppedForPerson: 3,
  charging: 4,
  waiting: 5,
  blocked: 6,
} as const;

export interface CastMobile {
  robot_id: string;
  name: string;
  job_ids: string[];
  size_m: P2;
  height_m: number | null;
  load_m: P3;
  waiting_place: P2 | null;
}

export interface CastArm {
  robot_id: string;
  name: string;
  job_id: string;
  base: P3;
  /** 0 for a bought arm: there is no joint model of it. */
  joints: number;
}

export interface Cast {
  mobiles: CastMobile[];
  arms: CastArm[];
  pallets: { station: string; full: number }[];
  people: number;
  person_radius_m: number;
}

export interface SimRun {
  report: SimReport;
  frames: TrackFrame[];
  cast: Cast;
}

export interface PlayResult {
  run: SimRun;
  plans: Plan[];
  limits: string[];
}

export interface AuthorOutcome {
  plan: Plan | null;
  report: SimReport | null;
  rounds: { plan: Plan | null; findings: Finding[]; report: SimReport | null }[];
  accepted: boolean;
  note: string;
}

export interface TwinState {
  site: string;
  layout: LayoutView;
  measurements: Measurement[];
  questions: Question[];
  blockers: string[];
  sizes_confirmed: boolean;
  demo_tape: Record<string, number>;
  brief: SiteBrief;
  proposal: Proposal | null;
  robots: RobotSpec[] | null;
  programs: Plan[];
}

export interface StartResult {
  state: TwinState;
  cloud?: P3[];
}
