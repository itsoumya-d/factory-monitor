import type { Job, JobKind, SiteBrief, Station } from "./types";
import { inside } from "./words";

/** One line of "What work is done here?". */
export interface Work {
  id: string;
  kind: "carry" | "stack" | "machine";
  from: string;
  to: string;
  /** What is moved, in the owner's words. */
  what: string;
  kg: number;
  /** Length, width and height in centimetres. */
  cm: [number, number, number];
  /** How often, in an hour. */
  perHour: number;
  /** Minutes people spend on it in one shift today. */
  minutes: number;
}

export const newWork = (n: number): Work => ({
  id: `work_${n}`,
  kind: "carry",
  from: "",
  to: "",
  what: "",
  kg: 10,
  cm: [60, 40, 30],
  perHour: 6,
  minutes: 60,
});

/** Why a line can't be used yet, or `null` when it can. */
export function workTrouble(w: Work): string | null {
  if (!w.from) return "Say where it starts.";
  if (w.kind !== "machine" && !w.to) return "Say where it goes.";
  if (w.kind !== "machine" && w.from === w.to) return "It has to go to another place.";
  if (!(w.kg > 0)) return "Type what it weighs.";
  if (!w.cm.every((v) => v > 0)) return "Type how large it is.";
  if (!(w.perHour > 0)) return "Type how often it is done.";
  if (!(w.minutes > 0)) return "Type how long people work on it.";
  return null;
}

const PALLET: [number, number] = [1.2, 1];

function jobOf(w: Work, name: (id: string) => string): Job {
  const load = { mass_kg: w.kg, size_m: w.cm.map((v) => v / 100) as [number, number, number] };
  const what = w.what.trim() || "goods";
  let kind: JobKind;
  let label: string;
  if (w.kind === "carry") {
    kind = { kind: "move", from: w.from, to: w.to, load, trips_per_h: w.perHour };
    label = `Carry ${what} from ${name(w.from)} to ${name(w.to)}`;
  } else if (w.kind === "stack") {
    // Four layers, but not higher than a person can reach.
    const layers = Math.max(1, Math.min(4, Math.floor(1.5 / load.size_m[2])));
    kind = { kind: "palletise", pick_station: w.from, pallet_station: w.to, item: load, items_per_min: w.perHour / 60, pallet_m: PALLET, stack_height_m: Math.round((0.16 + layers * load.size_m[2]) * 1000) / 1000 };
    label = `Stack ${what} from ${name(w.from)} on the pallet`;
  } else {
    kind = { kind: "tend", station: w.from, item: load, cycles_per_h: w.perHour };
    label = `Put ${what} into ${name(w.from)} and take it out`;
  }
  return { id: w.id, label, kind, labour_min_per_shift: w.minutes };
}

/** The brief for the engine, with the work that stays with people. */
export function buildBrief(site: string, works: Work[], stations: Station[], people: { label: string; minutes: number }[] = []): SiteBrief {
  const name = (id: string) => inside(stations.find((s) => s.id === id)?.label ?? id.replace(/_/g, " "));
  return {
    site,
    shift_h: 8,
    shifts_per_day: 1,
    people_share_aisles: true,
    floor_slope_pct: 0,
    access_points: [],
    jobs: [
      ...works.map((w) => jobOf(w, name)),
      ...people
        .filter((p) => p.label.trim() && p.minutes > 0)
        .map((p, i): Job => ({
          id: `people_${i + 1}`,
          label: p.label.trim(),
          kind: { kind: "human_only", reason: "You said that people do this." },
          labour_min_per_shift: p.minutes,
        })),
    ],
  };
}
