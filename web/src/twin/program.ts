import { duration, metres, percent } from "./format";
import type { LayoutView, Plan, Step } from "./types";
import { inside } from "./words";

/** Names of places by id, for programs. */
export function placeNames(l: LayoutView): Map<string, string> {
  const out = new Map(l.stations.map((s) => [s.id, inside(s.label)]));
  for (const d of l.doors) out.set(d.id, `the ${d.id.replace(/_/g, " ")}`);
  out.set("tray", "the tray");
  return out;
}

const SIGNALS: Record<string, string> = {
  load_ready: "Wait until a load is there",
  pallet_full: "Wait until the pallet is full",
  case_ready: "Wait for the next item",
};

const speed = (v: number) => `${Math.round(v * 100) / 100} metres a second`;

export function stepWords(s: Step, names: Map<string, string>): string {
  const place = (id: string) => names.get(id) ?? id;
  switch (s.do) {
    case "go_to":
      return `Drive to ${place(s.station)}${s.max_speed_m_s ? `, at most ${speed(s.max_speed_m_s)}` : ""}`;
    case "load":
      return `Take the load on board, ${Math.round(s.seconds)} seconds`;
    case "unload":
      return `Put the load down, ${Math.round(s.seconds)} seconds`;
    case "pick":
      return `Take the item at ${place(s.station)}, ${metres(s.height_m)} up`;
    case "place_on_pallet":
      return "Put it in the next free place on the pallet";
    case "place_at":
      return `Put the item down at ${place(s.station)}, ${metres(s.height_m)} up`;
    case "wait_for":
      return `${SIGNALS[s.signal] ?? `Wait for ${s.signal.replace(/_/g, " ")}`}, ${duration(s.timeout_s / 60)} at most`;
    case "wait":
      return `Stand still for ${Math.round(s.seconds * 10) / 10} seconds`;
  }
}

export function planWords(p: Plan, names: Map<string, string>): string[] {
  const out = p.steps.map((s) => stepWords(s, names));
  if (p.charge_below != null && p.charge_until != null) {
    out.push(`Between two rounds, charge when the battery is under ${percent(p.charge_below)}, and leave at ${percent(p.charge_until)}`);
  }
  return out;
}

/** What is different in a new program, in words. */
export function planChanges(before: Plan | null, after: Plan, names: Map<string, string>): string[] {
  if (!before) return planWords(after, names);
  const [a, b] = [planWords(before, names), planWords(after, names)];
  const out: string[] = [];
  if (before.robot_id !== after.robot_id) out.push("Another robot does the job");
  if (before.units !== after.units) out.push(`${after.units} ${after.units === 1 ? "robot" : "robots"} instead of ${before.units}`);
  const left = [...a];
  for (const line of b) {
    const i = left.indexOf(line);
    if (i >= 0) left.splice(i, 1);
    else out.push(`Now: ${line}`);
  }
  // A changed step is told once, by its new wording.
  const start = (s: string) => s.split(",")[0];
  for (const line of left) if (!b.some((n) => start(n) === start(line))) out.push(`No longer: ${line}`);
  return out;
}
