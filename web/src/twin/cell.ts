import type { Job, LayoutView, Load, P2, P3, Station } from "./types";

/** Height of an empty pallet, as in crates/robot-planner/src/cell.rs. */
export const PALLET_H = 0.16;
/** Work height when nobody gave one, as in the planner. */
const WORK_H = 0.9;

const wrap = (a: number) => Math.atan2(Math.sin(a), Math.cos(a));

/**
 * Item places in one pallet layer as (x, y, yaw) from the pallet centre: four blocks
 * turned against each other. The same search as `layer_pattern` in the planner, so the
 * stack on screen is the stack that was checked.
 */
export function layerPattern([p, q]: P2, [l, w]: P2): P3[] {
  const count = (room: number, size: number) => Math.max(0, Math.floor((room + 1e-9) / size));
  const fits = (a: number, b: number, limit: number) => a + b <= limit + 1e-9;
  let best = 0;
  let blocks: P2[] = [[0, 0], [0, 0], [0, 0], [0, 0]];
  for (let a = 0; a <= count(p, l); a++)
    for (let b = 0; b <= count(q, w); b++)
      for (let c = 0; c <= count(p - a * l, w); c++)
        for (let d = 0; d <= count(q, l); d++)
          for (let e = 0; e <= count(p, l); e++)
            for (let f = 0; f <= count(q - d * l, w); f++) {
              if (!fits(a * l, e * l, p) && !fits(b * w, f * w, q)) continue;
              let g = f === 0 ? count(p, w) : count(p - e * l, w);
              const h = count(q - b * w, l);
              if (!fits(d * l, h * l, q)) g = Math.min(g, count(p - c * w, w));
              const n = a * b + c * d + e * f + g * h;
              if (n > best) {
                best = n;
                blocks = [[a, b], [c, d], [e, f], [g, h]];
              }
            }
  const out: P3[] = [];
  blocks.forEach(([nx, ny], k) => {
    const [dx, dy] = k % 2 === 0 ? [l, w] : [w, l];
    const yaw = k % 2 === 0 ? 0 : Math.PI / 2;
    for (let ix = 0; ix < nx; ix++)
      for (let iy = 0; iy < ny; iy++) {
        const [x, y] = [(ix + 0.5) * dx, (iy + 0.5) * dy];
        out.push([k === 0 || k === 3 ? x - p / 2 : p / 2 - x, k < 2 ? y - q / 2 : q / 2 - y, yaw]);
      }
  });
  return out;
}

/** Where every item of a full pallet stands: x, y, bottom, yaw from the pallet centre. */
export function palletSlots(pallet: P2, item: Load, stack: number): [number, number, number, number][] {
  const [l, w, h] = item.size_m;
  const layer = layerPattern(pallet, [l, w]);
  const layers = Math.max(0, Math.floor((stack - PALLET_H + 1e-9) / h));
  const out: [number, number, number, number][] = [];
  for (let k = 1; k <= layers; k++) {
    // Every second layer is mirrored so that the layers lock together.
    const mirror = k % 2 === 0 ? -1 : 1;
    for (const [x, y, yaw] of layer) out.push([mirror * x, y, PALLET_H + (k - 1) * h, yaw]);
  }
  return out;
}

export interface HandoverGuess {
  /** Top of the waiting item, in the world. */
  pick: P3;
  /** Which way goods wait, outwards from the machine. */
  out: number;
  /** Where the item goes: the tray of a machine, or the middle of the pallet. */
  drop: P3;
}

/** Points at the edge of a station where an item can wait, with the way out. */
function edges(s: Station, item: Load): [P2, number][] {
  const work = s.work_height_m ?? WORK_H;
  const onTop = s.height_m <= work + 0.15;
  const inset = item.size_m[0] / 2 + 0.03;
  const f = s.footprint;
  const at = (u: number, v: number): P2 => [
    f.center[0] + Math.cos(f.yaw) * u - Math.sin(f.yaw) * v,
    f.center[1] + Math.sin(f.yaw) * u + Math.cos(f.yaw) * v,
  ];
  const out: [P2, number][] = [];
  for (let side = 0; side < 4; side++) {
    const axis = side % 2;
    const sign = side < 2 ? 1 : -1;
    const room = Math.max(0, f.half[axis] - item.size_m[1] / 2);
    const depth = f.half[1 - axis] + (onTop ? -inset : inset);
    const dir = wrap(f.yaw + (axis === 0 ? Math.PI / 2 : 0) + (sign > 0 ? 0 : Math.PI));
    const n = Math.ceil((room * 2) / 0.25);
    for (let i = 0; i <= n; i++) {
      const t = n === 0 ? 0 : -room + (2 * room * i) / n;
      out.push([axis === 0 ? at(t, sign * depth) : at(sign * depth, t), dir]);
    }
  }
  return out;
}

/**
 * Where an arm at `base` takes its items. The engine doesn't send this point for bought
 * arms, but a base always faces half way between the two points, so it can be found.
 */
export function guessHandover(job: Job, base: P3, l: LayoutView): HandoverGuess | null {
  const k = job.kind;
  if (k.kind !== "palletise" && k.kind !== "tend") return null;
  const from = l.stations.find((s) => s.id === (k.kind === "tend" ? k.station : k.pick_station));
  const spot = k.kind === "palletise" ? l.stations.find((s) => s.id === k.pallet_station) : null;
  if (!from) return null;
  const toward = (p: readonly number[]) => Math.atan2(p[1] - base[1], p[0] - base[0]);
  const z = (from.work_height_m ?? WORK_H) + k.item.size_m[2];
  let best: HandoverGuess | null = null;
  let score = Infinity;
  for (const [p, dir] of edges(from, k.item)) {
    const drops: P3[] = spot
      ? [[...spot.footprint.center, PALLET_H + k.item.size_m[2]]]
      : [-1, 1].map((s) => [
          p[0] + Math.cos(dir) - s * Math.sin(dir),
          p[1] + Math.sin(dir) + s * Math.cos(dir),
          WORK_H + k.item.size_m[2],
        ]);
    for (const drop of drops) {
      const off = Math.abs(wrap(wrap(toward(p) - base[2]) + wrap(toward(drop) - base[2])));
      const far = Math.hypot(p[0] - base[0], p[1] - base[1]) + Math.hypot(drop[0] - base[0], drop[1] - base[1]);
      const s = off * 3 + far;
      if (s < score) {
        score = s;
        best = { pick: [p[0], p[1], z], out: dir, drop };
      }
    }
  }
  return best;
}
