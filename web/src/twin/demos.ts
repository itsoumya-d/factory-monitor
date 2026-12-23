import type { Door, LayoutView, Station, StationKind } from "./types";

/** One thing on the plan: id, name, kind, x0, y0, x1, y1, height, work height. */
type Row = [string, string, StationKind, number, number, number, number, number, number?];

/** The made-up factories, small enough for a button and for the first picture. */
export interface Demo {
  id: string;
  name: string;
  line: string;
  /** True size of the hall, metres. */
  hall: [number, number];
  /** Size as the scan first sees it, before a tape has put it right. */
  size: [number, number];
  /** Seconds the scan takes on an ordinary computer. */
  seconds: number;
  plan: Row[];
}

const line = (id: string, y: number): Row[] => [
  [`${id}_preform`, "Preform store", "storage", 3, y - 1.5, 7, y + 1.5, 2.5, 1],
  [`${id}_blower`, "Blow moulder", "machine", 10, y - 1.8, 15, y + 1.8, 3, 1.1],
  [`${id}_filler`, "Filler", "wet_machine", 17.5, y - 2, 24, y + 2, 3, 1.1],
  [`${id}_labeller`, "Labeller", "machine", 26.5, y - 1, 30, y + 1, 2.2, 1],
  [`${id}_shrink`, "Shrink wrapper", "machine", 32.5, y - 1.2, 37, y + 1.2, 2.4, 0.9],
  [`${id}_conveyor`, "Case conveyor", "conveyor", 39, y - 0.4, 44, y + 0.4, 0.9, 0.9],
];

export const DEMOS: Demo[] = [
  {
    id: "workshop",
    name: "Small workshop",
    line: "Two benches, one test rig",
    hall: [10, 8],
    size: [11.3, 9],
    seconds: 3.5,
    plan: [
      ["parts_rack", "Parts rack", "storage", 0, 1.6, 0.6, 5.6, 2, 1],
      ["bench_1", "Assembly bench 1", "machine", 2.2, 1.3, 4.4, 2.1, 1.3, 0.9],
      ["bench_2", "Assembly bench 2", "machine", 2.2, 3, 4.4, 3.8, 1.3, 0.9],
      ["test_rig", "Leak test rig", "wet_machine", 5.7, 1.2, 7, 2.4, 1.7, 0.9],
      ["packing_table", "Packing table", "machine", 5.5, 4.45, 7.3, 5.35, 1, 0.9],
      ["ready_rack", "Ready goods rack", "storage", 2.4, 7.4, 5.4, 8, 1.8, 1],
    ],
  },
  {
    id: "bottling_plant",
    name: "Bottling plant",
    line: "One line, 60 bottles a minute",
    hall: [24, 16],
    size: [27.1, 18.1],
    seconds: 5,
    plan: [
      ["preform_store", "Preform store", "storage", 1, 11.6, 3.4, 14.4, 2.2, 1],
      ["blow_moulder", "Blow moulder", "machine", 5.4, 11.8, 8.6, 14, 2.4, 1.1],
      ["filler", "Rinser, filler and capper", "wet_machine", 10.2, 11.6, 14.4, 14.2, 2.6, 1.1],
      ["labeller", "Labeller", "machine", 15.6, 12.2, 17.6, 13.6, 1.9, 1],
      ["shrink_wrapper", "Shrink wrapper", "machine", 18.8, 12, 22, 13.8, 2.1, 0.9],
      ["pallet_store", "Pallet store", "storage", 17, 3, 20.6, 5.6, 1.6, 0.15],
      ["ro_skid", "Water treatment skid", "wet_machine", 9.4, 6.6, 13, 8, 2],
      ["raw_tank", "Raw water tank", "tank", 5.6, 6.3, 7.6, 8.3, 3.2],
      ["treated_tank", "Treated water tank", "tank", 5.6, 3.4, 7.6, 5.4, 3],
      ["office", "Office", "office", 0, 0, 4, 4, 2.7],
    ],
  },
  {
    id: "large_plant",
    name: "Large plant",
    line: "Two lines, racks and docks",
    hall: [60, 40],
    size: [67.8, 45.2],
    seconds: 12,
    plan: [
      ...line("a", 33),
      ...line("b", 23),
      ["wrapper", "Pallet wrapper", "machine", 50, 26.8, 52.6, 29.4, 2.6, 0.15],
      ["rack_1", "Rack 1", "storage", 20, 3, 38, 4.4, 4.5, 0.15],
      ["rack_2", "Rack 2", "storage", 20, 7.9, 38, 9.3, 4.5, 0.15],
      ["rack_3", "Rack 3", "storage", 20, 12.8, 38, 14.2, 4.5, 0.15],
      ["staging", "Dispatch staging", "storage", 48, 9, 52, 12, 1.5, 0.15],
      ["ro_skid", "Water treatment skid", "wet_machine", 7.5, 14.2, 12.5, 16.2, 2.2],
      ["tank_1", "Raw water tank", "tank", 2.5, 12, 5, 14.5, 3.6],
      ["tank_2", "Treated water tank", "tank", 2.5, 16, 5, 18.5, 3.6],
      ["office", "Office", "office", 0, 0, 8, 5, 3],
    ],
  },
];

/** A made-up factory as a layout at its true size, without asking the engine. */
export function layoutOf(d: Demo, doors: Door[] = []): LayoutView {
  const station = ([id, label, kind, x0, y0, x1, y1, height_m, work]: Row): Station => ({
    id,
    label,
    kind,
    footprint: { center: [(x0 + x1) / 2, (y0 + y1) / 2], half: [(x1 - x0) / 2, (y1 - y0) / 2], yaw: 0 },
    height_m,
    work_height_m: work ?? null,
    stage: null,
  });
  return {
    site: d.id,
    provenance: { kind: "simulated", scene: d.id },
    bounds: { min: [0, 0], max: d.hall },
    ceiling_m: null,
    stations: d.plan.map(station),
    doors,
    gaps: [],
    cell_m: 0.05,
    unknown_strips: [],
    unknown_share: 0,
  };
}

/** The bottling plant, for the picture on the first screen only. */
export const firstPicture = () =>
  layoutOf(DEMOS[1], [
    { id: "dispatch_door", a: [24, 2.6], b: [24, 6], height_m: null, is_exit: false },
    { id: "exit_south", a: [10.4, 0], b: [11.6, 0], height_m: 2.1, is_exit: true },
  ]);
