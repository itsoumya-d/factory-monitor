import type { Station } from "../types";
import { Kit } from "./kit";
import { PAINT as C } from "./palette";

export interface Kits {
  matte: Kit;
  metal: Kit;
  glass: Kit;
}

export const newKits = (): Kits => ({ matte: new Kit(), metal: new Kit(), glass: new Kit() });

/** Length, width and height of the space a machine may use, length first. */
interface Room {
  l: number;
  w: number;
  h: number;
  /** Height at which goods come out. */
  work: number;
}

/** Same numbers every time, so a machine looks the same after every answer. */
function dice(seed: string) {
  let s = 2166136261;
  for (const c of seed) s = Math.imul(s ^ c.charCodeAt(0), 16777619);
  return () => {
    s = Math.imul(s ^ (s >>> 15), 2246822507) ^ Math.imul(s ^ (s >>> 13), 3266489909);
    return ((s ^= s >>> 16) >>> 0) / 4294967296;
  };
}

const steps = (from: number, to: number, about: number) => {
  const n = Math.max(1, Math.round((to - from) / about));
  return Array.from({ length: n + 1 }, (_, i) => from + ((to - from) * i) / n);
};

function legs(k: Kits, r: Room, top: number, color: string = C.steelDark) {
  const [x, y] = [r.l / 2 - 0.06, r.w / 2 - 0.06];
  for (const sx of [-1, 1]) for (const sy of [-1, 1]) k.metal.box(sx * x, sy * y, 0, 0.06, 0.06, top, color);
}

function bottle(kit: Kit, x: number, y: number, z: number, h = 0.28) {
  const r = h * 0.15;
  kit.lathe(x, y, z, [[r, 0], [r, h * 0.68], [r * 0.4, h * 0.88], [r * 0.4, h], [0, h]], C.water, 7);
}

/** Lamp column that says a machine is running. */
function lamp(k: Kits, x: number, y: number, z: number, h: number) {
  k.metal.cyl(x, y, z, 0.018, h * 0.55, C.steelDark, 8);
  k.matte.cyl(x, y, z + h * 0.55, 0.04, h * 0.45, C.exit, 12);
}

function panel(k: Kits, x: number, y: number, z: number, side: 1 | -1) {
  k.matte.box(x, y, z, 0.42, 0.09, 0.36, C.ink);
  k.matte.box(x, y + side * 0.047, z + 0.12, 0.32, 0.012, 0.18, C.water, 0.002);
}

function belt(k: Kits, x0: number, x1: number, y: number, z: number, w: number, foot = true) {
  const [len, mid] = [x1 - x0, (x0 + x1) / 2];
  k.matte.box(mid, y, z - 0.05, len, w - 0.08, 0.045, C.rubber);
  for (const s of [-1, 1]) k.metal.box(mid, y + s * (w / 2 - 0.02), z - 0.09, len, 0.04, 0.12, C.steel);
  if (!foot) return;
  for (const x of steps(x0 + 0.1, x1 - 0.1, 1.2)) {
    for (const s of [-1, 1]) k.metal.box(x, y + s * (w / 2 - 0.03), 0, 0.05, 0.05, z - 0.08, C.steelDark);
  }
}

function carousel(k: Kits, x: number, y: number, z: number, r: number, h: number, bottles: number) {
  k.metal.cyl(x, y, z, r, 0.07, C.steel, 32);
  k.metal.cyl(x, y, z + 0.07, r * 0.42, h - 0.07, C.steelDark, 24);
  k.metal.cyl(x, y, z + h * 0.62, r * 0.98, h * 0.2, C.steel, 32);
  k.matte.cyl(x, y, z + h * 0.82, r * 0.6, h * 0.18, C.petrol, 24);
  const size = Math.min(0.3, h * 0.5);
  for (let i = 0; i < bottles; i++) {
    const a = (i / bottles) * 2 * Math.PI;
    bottle(k.matte, x + r * 0.84 * Math.cos(a), y + r * 0.84 * Math.sin(a), z + 0.07, size);
  }
}

function filler(k: Kits, r: Room) {
  k.metal.box(0, 0, 0.12, r.l, r.w, r.work - 0.18, C.steel);
  k.matte.box(0, 0, 0, r.l - 0.2, r.w - 0.2, 0.14, C.ink);
  const cab = r.h - r.work - 0.12;
  const big = Math.min(r.w * 0.4, r.l * 0.22);
  carousel(k, r.l * 0.08, 0, r.work, big, cab * 0.92, 18);
  carousel(k, -r.l * 0.3, r.w * 0.08, r.work, big * 0.62, cab * 0.8, 11);
  carousel(k, r.l * 0.37, r.w * 0.08, r.work, big * 0.5, cab * 0.86, 9);
  // Guard doors all round, held by posts, with a roof frame at full height.
  k.glass.box(0, 0, r.work - 0.04, r.l - 0.05, r.w - 0.05, cab + 0.04, C.glass, 0.002);
  for (const x of steps(-r.l / 2 + 0.03, r.l / 2 - 0.03, 1.3)) {
    for (const s of [-1, 1]) k.metal.box(x, s * (r.w / 2 - 0.03), r.work - 0.06, 0.06, 0.06, cab + 0.08, C.white);
  }
  for (const s of [-1, 1]) {
    k.metal.box(0, s * (r.w / 2 - 0.04), r.h - 0.12, r.l, 0.08, 0.12, C.white);
    k.metal.box(s * (r.l / 2 - 0.04), 0, r.h - 0.12, 0.08, r.w, 0.12, C.white);
  }
  panel(k, -r.l * 0.38, -r.w / 2 + 0.02, r.work - 0.62, -1);
}

function labeller(k: Kits, r: Room) {
  k.metal.box(0, 0, 0.1, r.l * 0.86, r.w, r.work - 0.2, C.white);
  k.matte.box(0, 0, 0, r.l * 0.8, r.w - 0.14, 0.12, C.ink);
  belt(k, -r.l / 2, r.l / 2, -r.w * 0.3, r.work, 0.24, false);
  carousel(k, 0, r.w * 0.06, r.work - 0.08, Math.min(r.w * 0.3, 0.42), (r.h - r.work) * 0.8, 9);
  // Two reels of labels: that is what tells it from the other machines.
  for (const s of [-1, 1]) {
    k.metal.cyl(s * r.l * 0.33, r.w * 0.26, r.work - 0.1, 0.04, r.h - r.work + 0.1, C.steelDark, 10);
    k.matte.cyl(s * r.l * 0.33, r.w * 0.26, r.work + 0.12, 0.22, 0.16, C.film, 26);
    k.matte.cyl(s * r.l * 0.33, r.w * 0.26, r.work + 0.13, 0.12, 0.165, C.petrol, 20);
  }
  panel(k, r.l * 0.24, -r.w / 2 + 0.02, r.work - 0.62, -1);
}

function shrinker(k: Kits, r: Room) {
  const tunnel = r.l * 0.46;
  belt(k, -r.l / 2, r.l / 2, 0, r.work, Math.min(0.7, r.w * 0.5));
  // The hot tunnel with its dark mouth.
  k.matte.box(-r.l * 0.04, 0, r.work + 0.36, tunnel, r.w, r.h - r.work - 0.36, C.white, 0.04);
  for (const s of [-1, 1]) k.matte.box(-r.l * 0.04, s * (r.w / 2 - 0.14), 0.1, tunnel, 0.28, r.work + 0.28, C.white, 0.03);
  k.matte.box(-r.l * 0.04, 0, r.work + 0.005, tunnel - 0.05, r.w - 0.56, 0.36, C.ink, 0.002);
  k.matte.box(-r.l * 0.04, 0, r.h - 0.3, tunnel + 0.02, r.w + 0.004, 0.1, C.petrol, 0.004);
  // A roll of film waits at the way in.
  k.metal.box(-r.l * 0.4, r.w * 0.4, 0, 0.08, 0.08, r.h * 0.8, C.steelDark);
  k.metal.box(-r.l * 0.4, -r.w * 0.4, 0, 0.08, 0.08, r.h * 0.8, C.steelDark);
  k.matte.rod(-r.l * 0.4, 0, r.h * 0.74, 0.17, r.w * 0.72, "y", C.film, 20);
  for (const x of [r.l * 0.3, r.l * 0.44]) bottlePack(k.matte, x, 0, r.work, 0);
  panel(k, r.l * 0.1, -r.w / 2 - 0.0, r.work - 0.1, -1);
}

/** Twelve bottles in film: the load of the demo lines. */
export function bottlePack(kit: Kit, x: number, y: number, z: number, yaw: number, size: [number, number, number] = [0.34, 0.255, 0.3]) {
  const [l, w, h] = size;
  const keep: [number, number][] = [];
  for (let i = 0; i < 4; i++) for (let j = 0; j < 3; j++) keep.push([(i - 1.5) * (l / 4), (j - 1) * (w / 3)]);
  const [s, c] = [Math.sin(yaw), Math.cos(yaw)];
  const at = (u: number, v: number): [number, number] => [x + c * u - s * v, y + s * u + c * v];
  const wide = Math.abs(c) > 0.5;
  kit.box(x, y, z, (wide ? l : w) * 0.97, (wide ? w : l) * 0.97, h * 0.74, C.water, 0.02);
  for (const [u, v] of keep) {
    const [px, py] = at(u, v);
    kit.lathe(px, py, z + h * 0.74, [[l * 0.1, 0], [l * 0.05, h * 0.14], [l * 0.05, h * 0.25], [0, h * 0.25]], C.cap, 6);
  }
}

export function carton(kit: Kit, x: number, y: number, z: number, l: number, w: number, h: number) {
  kit.box(x, y, z, l * 0.98, w * 0.98, h * 0.985, C.carton, 0.012);
  kit.box(x, y, z + h * 0.985, l * 0.96, 0.05, 0.004, C.cartonTape, 0);
}

/** A wooden pallet with its long side along x. Its top is 0.15 m high. */
export function pallet(kit: Kit, l = 1.2, w = 1, h = 0.15) {
  for (const y of [-1, 0, 1]) kit.box(0, y * (w / 2 - 0.05), 0, l, 0.1, h - 0.045, C.woodDark, 0.006);
  const n = 6;
  for (let i = 0; i < n; i++) kit.box(((i + 0.5) / n - 0.5) * l, 0, h - 0.045, (l / n) * 0.78, w, 0.045, C.wood, 0.006);
}

function blower(k: Kits, r: Room) {
  k.matte.box(0, 0, 0, r.l - 0.12, r.w - 0.12, 0.14, C.ink);
  const top = r.h * 0.82;
  k.matte.box(0, 0, 0.12, r.l, r.w, top - 0.12, C.white, 0.04);
  k.matte.box(0, 0, top - 0.3, r.l + 0.004, r.w + 0.004, 0.16, C.petrol, 0.004);
  for (const s of [-1, 1] as const) {
    // A big window on the moulds.
    k.matte.box(-r.l * 0.12, s * (r.w / 2 + 0.002), 0.7, r.l * 0.5, 0.01, top - 1.15, C.ink, 0.002);
    for (let i = 0; i < 4; i++) {
      k.metal.box((-0.3 + i * 0.12) * r.l, s * (r.w / 2 + 0.01), 0.85, r.l * 0.09, 0.02, top - 1.5, C.steel, 0.004);
    }
    k.glass.box(-r.l * 0.12, s * (r.w / 2 + 0.03), 0.7, r.l * 0.5, 0.02, top - 1.15, C.glass, 0.002);
    panel(k, r.l * 0.34, s * (r.w / 2 + 0.03), 1, s);
  }
  // Hopper for the preforms.
  k.metal.lathe(-r.l * 0.3, 0, top, [[0.14, 0], [Math.min(0.42, r.w * 0.3), r.h - top], [Math.min(0.36, r.w * 0.26), r.h - top], [0, (r.h - top) * 0.6]], C.steel, 24);
  k.metal.box(r.l * 0.22, 0, top, r.l * 0.3, r.w * 0.5, (r.h - top) * 0.7, C.steelDark);
}

function cabinet(k: Kits, r: Room) {
  const top = r.h * 0.9;
  k.matte.box(0, 0, 0, r.l - 0.1, r.w - 0.1, 0.12, C.ink);
  k.matte.box(0, 0, 0.1, r.l, r.w, top - 0.1, C.white, 0.035);
  k.matte.box(0, 0, top * 0.72, r.l + 0.004, r.w + 0.004, 0.1, C.petrol, 0.004);
  for (const s of [-1, 1] as const) {
    k.matte.box(-r.l * 0.14, s * (r.w / 2 + 0.002), top * 0.3, r.l * 0.44, 0.01, top * 0.34, C.ink, 0.002);
    k.glass.box(-r.l * 0.14, s * (r.w / 2 + 0.012), top * 0.3, r.l * 0.44, 0.012, top * 0.34, C.glass, 0.002);
    if (r.l > 1.1) panel(k, r.l * 0.3, s * (r.w / 2 + 0.02), top * 0.34, s);
  }
  lamp(k, r.l * 0.4, 0, top, r.h - top);
}

function bench(k: Kits, r: Room, rand: () => number) {
  const top = Math.min(r.work, r.h);
  k.matte.box(0, 0, top - 0.05, r.l, r.w, 0.05, C.wood);
  legs(k, r, top - 0.05);
  k.metal.box(0, 0, 0.18, r.l - 0.2, r.w - 0.24, 0.03, C.steel);
  const back = r.h - top;
  if (back > 0.2) {
    // A board with tools at the back, parts in front.
    for (const s of [-1, 1]) k.metal.box(s * (r.l / 2 - 0.05), r.w / 2 - 0.04, top, 0.04, 0.04, back, C.steelDark);
    k.matte.box(0, r.w / 2 - 0.04, top + 0.08, r.l - 0.12, 0.02, back - 0.08, C.petrol);
    for (let i = 0; i < 7; i++) {
      const x = (i / 6 - 0.5) * (r.l - 0.45);
      k.metal.box(x, r.w / 2 - 0.058, top + back * 0.35, 0.03 + rand() * 0.03, 0.015, back * (0.25 + rand() * 0.3), C.steel);
    }
  }
  for (const x of [-r.l * 0.3, r.l * 0.24]) {
    // Water purifiers half put together.
    const h = Math.min(0.34, Math.max(0.08, r.h - top - 0.02));
    k.matte.box(x, -r.w * 0.1, top, 0.26, 0.2, h, C.board, 0.02);
    k.matte.box(x, -r.w * 0.1 - 0.102, top + h * 0.3, 0.16, 0.008, h * 0.45, C.water, 0.002);
  }
  k.matte.box(0, -r.w * 0.12, top, 0.34, 0.24, Math.min(0.12, Math.max(0.03, r.h - top)), C.cap);
}

function rig(k: Kits, r: Room) {
  k.metal.box(0, 0, 0.12, r.l, r.w, 0.06, C.steelDark);
  legs(k, { ...r, h: r.h }, r.h, C.steel);
  // A basin of water with a purifier on test above it.
  k.metal.box(0, 0, 0.18, r.l - 0.1, r.w - 0.1, r.work - 0.34, C.steel);
  k.glass.box(0, 0, r.work - 0.16, r.l - 0.12, r.w - 0.12, 0.15, C.water, 0.004);
  k.matte.box(0, 0, r.work - 0.15, r.l - 0.16, r.w - 0.16, 0.05, C.water, 0.004);
  const top = r.h - 0.06;
  for (const s of [-1, 1]) {
    k.metal.box(0, s * (r.w / 2 - 0.05), top, r.l, 0.05, 0.06, C.steelDark);
    k.metal.box(s * (r.l / 2 - 0.05), 0, top, 0.05, r.w, 0.06, C.steelDark);
  }
  for (const x of steps(-r.l / 2 + 0.3, r.l / 2 - 0.3, 0.4)) {
    k.matte.cyl(x, r.w * 0.12, r.work + 0.14, 0.07, Math.max(0.1, r.h - r.work - 0.24), C.petrol, 14);
    k.metal.cyl(x, r.w * 0.12, top - 0.12, 0.02, 0.14, C.steel, 8);
  }
  k.matte.rod(0, -r.w * 0.36, r.work + 0.42, 0.1, 0.04, "y", C.board, 18);
}

function skid(k: Kits, r: Room) {
  k.metal.box(0, 0, 0, r.l, r.w, 0.12, C.petrolDark);
  for (const x of steps(-r.l / 2 + 0.05, r.l / 2 - 0.05, 1.5)) {
    k.metal.box(x, r.w * 0.22, 0.1, 0.07, 0.07, r.h - 0.1, C.steel);
    k.metal.box(x, -r.w * 0.02, 0.1, 0.07, 0.07, r.h - 0.1, C.steel);
  }
  // Long white pressure tubes with blue ends.
  const rows = Math.max(3, Math.floor((r.h - 0.7) / 0.34));
  for (let i = 0; i < rows; i++) {
    const z = 0.62 + (i * (r.h - 0.85)) / Math.max(1, rows - 1);
    k.matte.rod(0, r.w * 0.1, z, 0.115, r.l * 0.88, "x", C.board, 18);
    for (const s of [-1, 1]) k.matte.rod(s * r.l * 0.455, r.w * 0.1, z, 0.125, r.l * 0.05, "x", C.petrol, 18);
  }
  for (const x of [-r.l * 0.3, 0]) {
    k.matte.rod(x, -r.w * 0.3, 0.34, 0.15, 0.52, "x", C.petrol, 18);
    k.metal.cyl(x + 0.36, -r.w * 0.3, 0.12, 0.13, 0.42, C.steel, 18);
  }
  for (let i = 0; i < 2; i++) k.matte.cyl(r.l * 0.24 + i * 0.4, -r.w * 0.28, 0.12, 0.15, Math.min(1.3, r.h * 0.65), C.water, 20);
}

function compressor(k: Kits, r: Room) {
  const rad = Math.min(r.w * 0.36, r.h * 0.26);
  k.matte.rod(0, 0, rad + 0.14, rad, r.l * 0.94, "x", C.petrol, 26);
  for (const s of [-1, 1]) k.metal.box(s * r.l * 0.32, 0, 0, 0.1, r.w * 0.6, 0.2, C.ink);
  const deck = 2 * rad + 0.14;
  k.metal.box(0, 0, deck - 0.03, r.l * 0.8, r.w * 0.5, 0.05, C.steelDark);
  k.metal.rod(-r.l * 0.24, 0, deck + 0.22, 0.19, r.l * 0.28, "x", C.steel, 20);
  k.metal.box(r.l * 0.18, 0, deck, r.l * 0.26, r.w * 0.46, r.h - deck, C.steelDark, 0.05);
  k.matte.rod(0, -r.w * 0.28, deck + 0.24, 0.22, 0.06, "y", C.ink, 22);
}

function wrapper(k: Kits, r: Room) {
  const side = Math.min(r.l, r.w);
  k.metal.box(0, 0, 0, r.l, r.w * 0.82, 0.06, C.steelDark);
  k.metal.cyl(-r.l / 2 + side * 0.46, 0, 0.06, side * 0.42, 0.08, C.steel, 36);
  const x = r.l / 2 - 0.22;
  k.matte.box(x, 0, 0, 0.42, 0.5, r.h, C.white, 0.04);
  k.matte.box(x - 0.215, 0, 0.3, 0.012, 0.2, r.h - 0.5, C.ink, 0.002);
  k.matte.cyl(x - 0.36, 0, r.h * 0.36, 0.13, 0.52, C.film, 22);
  k.metal.box(x - 0.26, 0, r.h * 0.33, 0.24, 0.3, 0.05, C.petrol);
  panel(k, x, -0.27, 1.05, -1);
}

function tank(k: Kits, r: Room) {
  const rad = Math.min(r.l, r.w) / 2;
  const foot = Math.min(0.4, r.h * 0.12);
  const dome = Math.min(rad * 0.4, r.h * 0.14);
  const neck = 0.12;
  for (let i = 0; i < 4; i++) {
    const a = Math.PI / 4 + (i * Math.PI) / 2;
    k.metal.cyl(rad * 0.74 * Math.cos(a), rad * 0.74 * Math.sin(a), 0, 0.07, foot + 0.12, C.steelDark, 10);
  }
  const wall = r.h - neck - dome;
  const profile: [number, number][] = [[0, foot * 0.7], [rad * 0.7, foot * 0.85], [rad, foot + 0.12]];
  profile.push([rad, wall]);
  for (let i = 1; i <= 5; i++) {
    const a = (i / 5) * (Math.PI / 2);
    profile.push([Math.max(0.2, rad * Math.cos(a)), wall + dome * Math.sin(a)]);
  }
  k.metal.lathe(0, 0, 0, profile, C.steel, 44);
  k.metal.cyl(0, 0, r.h - neck - 0.02, Math.min(0.3, rad * 0.36), neck + 0.02, C.steelDark, 24);
  const mid = foot + (wall - foot) * 0.6;
  k.matte.lathe(0, 0, 0, [[rad + 0.006, mid], [rad + 0.006, mid + 0.34]], C.petrol, 44);
  // Ladder.
  for (const s of [-1, 1]) k.metal.box(s * 0.17, -rad - 0.05 + 0.08, foot, 0.035, 0.035, wall - foot + 0.1, C.steelDark);
  for (const z of steps(foot + 0.15, wall, 0.3)) k.metal.box(0, -rad + 0.03, z, 0.34, 0.03, 0.025, C.steelDark);
  k.metal.rod(rad * 0.72, rad * 0.3, foot * 0.7, 0.05, rad * 0.5, "x", C.petrolDark, 12);
}

function goods(k: Kits, x: number, y: number, z: number, w: number, d: number, h: number, rand: () => number) {
  if (rand() < 0.14) return;
  let at = x - w / 2;
  while (at < x + w / 2 - 0.12) {
    const l = Math.min(0.24 + rand() * 0.26, x + w / 2 - at);
    const tall = Math.max(0.1, h * (0.45 + rand() * 0.45));
    if (rand() > 0.12) carton(k.matte, at + l / 2, y, z, l * 0.94, d * 0.86, tall);
    at += l;
  }
}

function shelves(k: Kits, r: Room, rand: () => number) {
  // Deep stores are two racks back to back.
  const rows = r.w > 1.7 ? [-r.w * 0.29, r.w * 0.29] : [0];
  const deep = rows.length > 1 ? r.w * 0.42 : r.w;
  const xs = steps(-r.l / 2 + 0.03, r.l / 2 - 0.03, 1.1);
  const zs = steps(0.12, r.h - 0.12, 0.52).slice(0, -1);
  const lift = (r.h - 0.24) / zs.length;
  for (const y of rows) {
    for (const x of xs) for (const s of [-1, 1]) k.matte.box(x, y + s * (deep / 2 - 0.03), 0, 0.05, 0.05, r.h, C.rack);
    for (const z of [...zs, r.h - 0.12]) k.matte.box(0, y, z, r.l, deep - 0.02, 0.03, C.shelf);
    for (const z of zs) {
      for (let i = 0; i < xs.length - 1; i++) {
        goods(k, (xs[i] + xs[i + 1]) / 2, y, z + 0.03, xs[i + 1] - xs[i] - 0.1, deep, lift - 0.06, rand);
      }
    }
  }
}

function palletLoad(k: Kits, h: number, l: number, w: number, rand: () => number) {
  pallet(k.matte, l, w);
  const layers = Math.max(1, Math.floor((h - 0.15) / 0.3));
  const lh = (h - 0.15) / layers;
  for (let i = 0; i < layers; i++) {
    k.matte.box(0, 0, 0.15 + i * lh, l * 0.96, w * 0.96, lh * 0.97, rand() < 0.5 ? C.water : C.film, 0.025);
  }
}

function palletRack(k: Kits, r: Room, rand: () => number, x: number, y: number, yaw: number) {
  const bays = steps(-r.l / 2 + 0.05, r.l / 2 - 0.05, 2.7);
  const levels = steps(0, r.h, 1.55).slice(0, -1);
  const lift = r.h / levels.length;
  for (const b of bays) {
    for (const s of [-1, 1]) k.matte.box(b, s * (r.w / 2 - 0.05), 0, 0.1, 0.1, r.h, C.rack);
    for (const z of steps(0.4, r.h - 0.3, 1)) k.matte.box(b, 0, z, 0.04, r.w - 0.1, 0.04, C.rack);
  }
  for (const z of levels.slice(1)) {
    for (const s of [-1, 1]) k.matte.box(0, s * (r.w / 2 - 0.05), z - 0.1, r.l, 0.06, 0.1, C.shelf);
  }
  for (const z of levels) {
    for (let i = 0; i < bays.length - 1; i++) {
      for (const s of [-1, 1]) {
        if (rand() < 0.3) continue;
        const px = (bays[i] + bays[i + 1]) / 2 + s * 0.64;
        const [c, n] = [Math.cos(yaw), Math.sin(yaw)];
        k.matte.at(x + c * px, y + n * px, z, yaw);
        palletLoad(k, Math.min(1.35, lift - 0.25) * (0.7 + rand() * 0.3), 1.15, Math.min(1, r.w - 0.2), rand);
        k.matte.at(x, y, 0, yaw);
      }
    }
  }
}

function palletYard(k: Kits, r: Room, rand: () => number, x: number, y: number, yaw: number) {
  const [nx, ny] = [Math.max(1, Math.floor(r.l / 1.24)), Math.max(1, Math.floor(r.w / 1.04))];
  for (let i = 0; i < nx; i++) {
    for (let j = 0; j < ny; j++) {
      const [u, v] = [((i + 0.5) / nx - 0.5) * r.l, ((j + 0.5) / ny - 0.5) * r.w];
      const [c, s] = [Math.cos(yaw), Math.sin(yaw)];
      k.matte.at(x + c * u - s * v, y + s * u + c * v, 0, yaw);
      palletLoad(k, i === 0 && j === 0 ? r.h : r.h * (0.6 + 0.4 * rand()), Math.min(1.2, r.l), Math.min(1, r.w), rand);
    }
  }
  k.matte.at(x, y, 0, yaw);
}

function office(k: Kits, r: Room) {
  const t = 0.12;
  const [sill, head] = [0.95, Math.min(r.h - 0.3, 2.1)];
  for (const s of [-1, 1]) {
    k.matte.box(0, s * (r.w / 2 - t / 2), 0, r.l, t, sill, C.board);
    k.matte.box(0, s * (r.w / 2 - t / 2), head, r.l, t, r.h - head - 0.12, C.board);
    k.matte.box(s * (r.l / 2 - t / 2), 0, 0, t, r.w, sill, C.board);
    k.matte.box(s * (r.l / 2 - t / 2), 0, head, t, r.w, r.h - head - 0.12, C.board);
    for (const x of steps(-r.l / 2 + 0.06, r.l / 2 - 0.06, 1.3)) k.matte.box(x, s * (r.w / 2 - t / 2), sill, 0.08, t, head - sill, C.board);
    for (const y of steps(-r.w / 2 + 0.06, r.w / 2 - 0.06, 1.3)) k.matte.box(s * (r.l / 2 - t / 2), y, sill, t, 0.08, head - sill, C.board);
  }
  k.glass.box(0, 0, sill, r.l - 0.1, r.w - 0.1, head - sill, C.glass, 0.002);
  k.matte.box(0, 0, 0.02, r.l - 0.2, r.w - 0.2, 0.04, C.wood);
  k.matte.box(r.l * 0.1, r.w * 0.2, 0.06, 1.3, 0.65, 0.7, C.woodDark);
  k.matte.box(r.l * 0.1, r.w * 0.24, 0.76, 0.5, 0.04, 0.34, C.ink);
  k.matte.box(0, 0, r.h - 0.12, r.l, r.w, 0.12, C.white);
  k.matte.box(r.l * 0.3, -r.w / 2 - 0.005, 0.02, 0.85, 0.03, 2, C.petrol);
  k.matte.box(r.l * 0.3, r.w / 2 + 0.005, 0.02, 0.85, 0.03, 2, C.petrol);
}

function conveyor(k: Kits, r: Room) {
  for (const s of [-1, 1]) k.metal.box(0, s * (r.w / 2 - 0.025), r.h - 0.16, r.l, 0.05, 0.16, C.petrol);
  for (const x of steps(-r.l / 2 + 0.06, r.l / 2 - 0.06, 0.125)) k.metal.rod(x, 0, r.h - 0.045, 0.036, r.w - 0.1, "y", C.steel, 9);
  for (const x of steps(-r.l / 2 + 0.2, r.l / 2 - 0.2, 1.5)) {
    for (const s of [-1, 1]) k.metal.box(x, s * (r.w / 2 - 0.04), 0, 0.06, 0.06, r.h - 0.1, C.steelDark);
    k.metal.box(x, 0, 0.25, 0.04, r.w - 0.1, 0.04, C.steelDark);
  }
}

/** Draws one station into the kits, exactly as big as it was measured. */
export function drawStation(k: Kits, s: Station) {
  if (s.kind === "pallet_spot") return;
  const [hl, hw] = s.footprint.half;
  const along = hl >= hw;
  const yaw = s.footprint.yaw + (along ? 0 : Math.PI / 2);
  const [x, y] = s.footprint.center;
  for (const kit of [k.matte, k.metal, k.glass]) kit.at(x, y, 0, yaw);
  const h = Math.max(0.1, s.height_m);
  const r: Room = {
    l: 2 * Math.max(hl, hw),
    w: 2 * Math.min(hl, hw),
    h,
    work: Math.min(Math.max(s.work_height_m ?? h * 0.45, 0.3), h),
  };
  const rand = dice(s.id);
  const name = `${s.label} ${s.id}`.toLowerCase();
  const is = (...words: string[]) => words.some((w) => name.includes(w));
  if (s.kind === "tank") return tank(k, r);
  if (s.kind === "office") return office(k, r);
  if (s.kind === "conveyor") return conveyor(k, r);
  if (s.kind === "storage") {
    if (h > 2.8) return palletRack(k, r, rand, x, y, yaw);
    if (is("pallet", "staging", "dispatch") || (s.work_height_m ?? 1) < 0.4) return palletYard(k, r, rand, x, y, yaw);
    return shelves(k, r, rand);
  }
  if (s.kind === "unlabelled") {
    k.matte.box(0, 0, 0, r.l, r.w, r.h, C.board, 0.03);
    return;
  }
  if (is("fill", "rins", "capp")) return filler(k, r);
  if (is("label")) return labeller(k, r);
  if (is("shrink")) return shrinker(k, r);
  if (is("wrapper", "wrapping")) return wrapper(k, r);
  if (is("blow", "mould", "mold")) return blower(k, r);
  if (is("bench", "table", "desk")) return bench(k, r, rand);
  if (is("treatment", "skid", "ro plant", "filter")) return skid(k, r);
  if (is("compressor", "pump")) return compressor(k, r);
  if (is("rig", "test", "leak")) return rig(k, r);
  return cabinet(k, r);
}
