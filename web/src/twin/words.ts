import { forceAsWeight, giveOrTake, metres, newtons, watts } from "./format";
import type { Assignment, Candidate, Check, Effort, Gap, Measurement, Question, RobotSpec, Station, TwinState } from "./types";

/** Plain words for everything on the screen. Every sentence must sound right read aloud. */

const lower = (s: string) => s.charAt(0).toLowerCase() + s.slice(1);

/** "Packing table" becomes "the packing table". Names such as "Oven 1" and "CNC lathe" keep their capital. */
export function inside(label: string): string {
  if (/\d$|^the /i.test(label)) return label;
  return `the ${/^[A-Z][a-z]/.test(label) ? lower(label) : label}`;
}

/** "I make the filler 2.60 m high", or "I say Oven 1 is 2.60 m high" to keep two numbers apart. */
function sized(m: Measurement, stations: Station[], how: string): string {
  const s = stations.find((x) => x.id === m.subject);
  const who = s ? inside(s.label) : m.label;
  const v = metres(m.value_m);
  return /\d$/.test(who) ? `I say ${who} is ${v} ${how}.` : `I make ${who} ${v} ${how}.`;
}

/** "I make the hall 27.1 m long." */
export function claim(m: Measurement, stations: Station[]): string {
  const v = metres(m.value_m);
  switch (m.kind) {
    case "room_length":
      return `I make the hall ${v} long.`;
    case "room_width":
      return `I make the hall ${v} wide.`;
    case "ceiling_height":
      return `I make the lowest beam under the roof ${v} high.`;
    case "station_length":
      return sized(m, stations, "long");
    case "station_width":
      return sized(m, stations, "deep");
    case "station_height":
      return sized(m, stations, "high");
    case "gap_width":
      return `I make the ${lower(m.label)} ${v}.`;
    case "door_width":
      return `I make the ${lower(m.label).replace("width of ", "door ")} ${v} wide.`;
    case "reference":
      return `${m.label}: ${v}.`;
  }
}

/** "To bench 2" for a gap, seen from one of its sides. */
export function gapTo(g: Gap | undefined, from: string, stations: Station[]): string {
  const other = g?.between.find((b) => b !== from) ?? "";
  if (other.startsWith("wall:")) return `To the ${other.slice(5)} wall`;
  const s = stations.find((x) => x.id === other);
  return s ? `To ${inside(s.label)}` : "Gap";
}

export function doubt(m: Measurement): string {
  return m.status.state === "corrected" ? "You measured this one." : `It may be off by ${giveOrTake(m.sigma_m)}.`;
}

/** Why the engine asks for this size. */
export function whyAsk(q: Question): string {
  const at = /changes at ([\d.]+) metres/.exec(q.why);
  if (at) {
    const v = metres(Number(at[1]));
    if (q.measurement_id === "room:ceiling") return `Under ${v}, one of the robots does not fit below it.`;
    return `Under ${v}, one of the robots has to go slowly, or can't pass at all.`;
  }
  if (/scale/.test(q.why)) return "This one size puts all the others right.";
  return q.why;
}

const CHECKS: Record<string, string> = {
  Payload: "Weight it carries",
  "Payload with gripper": "Weight it lifts",
  "Load fits on top": "Room on top",
  "Aisle width": "Gap on the way",
  "Room to turn": "Room to turn",
  "Clear height": "Height under the roof",
  "Door width": "Door width",
  "Door height": "Door height",
  Slope: "Slope of the floor",
  Reach: "How far it reaches",
  "Working height": "How high it works",
  "Splash protection": "Safe near water",
  "Keeps up": "Fast enough",
  "Ready for daily work": "Ready for daily work",
  Fence: "Needs a fence",
  "Room to stand": "Room to stand",
};

export const checkName = (c: Check) => CHECKS[c.name] ?? c.name;

/** A number with its unit, short enough for a bar. */
export function amount(v: number, unit: string): string {
  switch (unit) {
    case "m":
      return metres(v);
    case "kg":
      return `${Math.round(v * 10) / 10} kg`;
    case "%":
      return `${Math.round(v * 10) / 10} %`;
    case "IP":
      return `IP${Math.round(v)}`;
    case "":
      return String(Math.round(v * 100) / 100);
    default:
      return `${Math.round(v * 10) / 10} ${unit.replace("trips/h", "trips an hour").replace("items/min", "items a minute")}`;
  }
}

/** Checks that are a plain yes or no have no use for a bar. */
export const hasBar = (c: Check) => c.unit !== "" && c.unit !== "IP" && c.have !== null && c.need > 0;

/** The one check that rules a robot out most clearly. */
export function mainReason(c: Candidate): Check | null {
  const failed = c.checks.filter((k) => k.verdict === "fail");
  const ratio = (k: Check) => (k.have === null ? 1 : k.need > 0 ? k.have / k.need : 0);
  if (failed.length > 0) return failed.sort((a, b) => ratio(a) - ratio(b))[0];
  return c.checks.find((k) => k.verdict === "unknown") ?? null;
}

const CLASSES: Record<string, string> = {
  amr: "A flat robot that carries things on its back",
  amr_low_cost: "A low-cost robot that carries things on its back",
  autonomous_forklift: "A forklift without a driver",
  autonomous_pallet_truck: "A pallet truck without a driver",
  cobot_arm: "An arm that picks up and puts down",
  palletising_arm: "A big arm that stacks pallets",
  scara: "A small, fast arm",
  delta: "A very fast arm for light things",
  mobile_manipulator: "An arm on wheels",
  floor_scrubber: "A robot that washes the floor",
  humanoid: "A robot that walks",
};

export const classWords = (r: RobotSpec | undefined) => CLASSES[r?.class ?? ""] ?? "A robot";

/** "MiR250" from "Mobile Industrial Robots MiR250". */
export const shortName = (r: RobotSpec) => r.model.replace(/ \(.*$/, "");

export function robotName(a: Assignment, robots: RobotSpec[] | null): string {
  const r = robots?.find((x) => x.id === a.chosen);
  if (r) return shortName(r);
  return a.concept ? a.concept.name : "No robot";
}

/** How hard a robot works, each as a number and as something one can picture. */
export function effortWords(e: Effort): { name: string; value: string; plain: string }[] {
  const out: { name: string; value: string; plain: string }[] = [];
  if (e.traction_force_n) {
    out.push({ name: "How hard it pulls", value: newtons(e.traction_force_n), plain: `Like holding up ${forceAsWeight(e.traction_force_n)}` });
  }
  if (e.grip_force_n) {
    out.push({ name: e.traction_force_n ? "How hard it lifts" : "How hard it grips", value: newtons(e.grip_force_n), plain: `Like holding up ${forceAsWeight(e.grip_force_n)}` });
  }
  if (e.peak_joint_torque_nm && !e.traction_force_n) {
    out.push({
      name: "Load on its shoulder",
      value: `${Math.round(e.peak_joint_torque_nm)} N·m`,
      plain: `Like ${forceAsWeight(e.peak_joint_torque_nm)} on the end of a 1 m bar`,
    });
  }
  const fans = Math.max(1, Math.round(e.average_power_w / 70));
  out.push({ name: "Power it uses", value: watts(e.average_power_w), plain: `Like ${fans} ceiling ${fans === 1 ? "fan" : "fans"}` });
  out.push({ name: "In one shift", value: `${(e.energy_per_shift_wh / 1000).toFixed(1)} units`, plain: "One unit is 1 kWh on your bill" });
  return out;
}

/** "2 doors and 22 gaps". */
export function foundWords(s: TwinState): string {
  const n = s.layout.stations.length;
  const d = s.layout.doors.length;
  const g = s.layout.gaps.length;
  const parts = [`${n} ${n === 1 ? "thing" : "things"} on the floor`, ...(d > 0 ? [`${d} ${d === 1 ? "door" : "doors"}`] : [])];
  return `I found ${parts.join(", ")} and ${g} ${g === 1 ? "gap" : "gaps"} between them.`;
}

/** Codes of findings that only say how a run was set up, not that something went wrong. */
const ROUTINE = new Set(["run_too_short"]);
export const worthTelling = (code: string) => !ROUTINE.has(code);
