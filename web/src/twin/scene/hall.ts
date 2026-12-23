import { BoxGeometry, CanvasTexture, Mesh, MeshStandardMaterial, PlaneGeometry, SRGBColorSpace, type Texture } from "three";
import type { Door, LayoutView, Obb, P2 } from "../types";
import type { Kits } from "./machines";
import { PAINT as C } from "./palette";

export const WALL = 0.16;

export function corners(o: Obb): P2[] {
  const [s, c] = [Math.sin(o.yaw), Math.cos(o.yaw)];
  const [l, w] = o.half;
  return ([[l, w], [-l, w], [-l, -w], [l, -w]] as P2[]).map(([u, v]) => [
    o.center[0] + c * u - s * v,
    o.center[1] + s * u + c * v,
  ]);
}

/** Marked photos show a piece of floor and know nothing of the walls. */
export const wallsKnown = (l: LayoutView) => l.provenance?.kind !== "camera_model";

/** Height of the walls, cut low so that one can look in. */
export function wallHeight(l: LayoutView): number {
  if (!wallsKnown(l)) return 0.02;
  const big = Math.max(l.bounds.max[0] - l.bounds.min[0], l.bounds.max[1] - l.bounds.min[1]);
  return Math.min(Math.max(big * 0.055, 0.65), 2);
}

/** Where along a wall there are doors: [from, to, exit]. */
function openings(doors: Door[], axis: 0 | 1, at: number): [number, number, boolean][] {
  const across = 1 - axis;
  return doors
    .filter((d) => Math.abs(d.a[across] - at) < 0.3 && Math.abs(d.b[across] - at) < 0.3)
    .map((d): [number, number, boolean] => [Math.min(d.a[axis], d.b[axis]), Math.max(d.a[axis], d.b[axis]), d.is_exit])
    .sort((a, b) => a[0] - b[0]);
}

export function drawWalls(k: Kits, l: LayoutView) {
  if (!wallsKnown(l)) return;
  const { min, max } = l.bounds;
  const h = wallHeight(l);
  const t = WALL;
  k.matte.at(0, 0);
  const wall = (axis: 0 | 1, at: number, out: number) => {
    const [from, to] = [min[axis] - t, max[axis] + t];
    const piece = (a: number, b: number) => {
      if (b - a < 0.01) return;
      const mid = (a + b) / 2;
      const [x, y, w, d] = axis === 0 ? [mid, at + (out * t) / 2, b - a, t] : [at + (out * t) / 2, mid, t, b - a];
      k.matte.box(x, y, -0.03, w, d, h, C.wall, 0.004);
      // The cut edge of the board, darker, as in a section drawing.
      k.matte.box(x, y, h - 0.03, w, d, 0.03, C.cut, 0.002);
    };
    let next = from;
    for (const [a, b, exit] of openings(l.doors, axis, at)) {
      piece(next, a);
      next = b;
      const mid = (a + b) / 2;
      const [x, y] = axis === 0 ? [mid, at + (out * t) / 2] : [at + (out * t) / 2, mid];
      // Door sill, green where people leave in an emergency.
      k.matte.box(x, y, -0.03, axis === 0 ? b - a : t, axis === 0 ? t : b - a, 0.042, exit ? C.exit : C.cut, 0.002);
      for (const e of [a + 0.04, b - 0.04]) {
        const [px, py] = axis === 0 ? [e, y] : [x, e];
        const [w, d] = axis === 0 ? [0.08, t + 0.03] : [t + 0.03, 0.08];
        k.matte.box(px, py, 0.012, w, d, h + 0.05, exit ? C.exit : C.ink, 0.01);
      }
    }
    piece(next, to);
  };
  wall(0, min[1], -1);
  wall(0, max[1], 1);
  wall(1, min[0], -1);
  wall(1, max[0], 1);
}

/** The floor slab with everything painted on it, as one picture. */
export class Slab {
  readonly mesh: Mesh<PlaneGeometry, MeshStandardMaterial>;
  readonly base: Mesh<BoxGeometry, MeshStandardMaterial>;
  private map: Texture | null = null;

  constructor(l: LayoutView, env: Texture | null) {
    const { min, max } = l.bounds;
    const [w, d] = [max[0] - min[0], max[1] - min[1]];
    const material = new MeshStandardMaterial({ roughness: 0.86, metalness: 0, envMap: env, envMapIntensity: 0.26, transparent: true });
    this.mesh = new Mesh(new PlaneGeometry(w, d), material);
    this.mesh.position.set((min[0] + max[0]) / 2, (min[1] + max[1]) / 2, 0);
    this.mesh.receiveShadow = true;
    const side = new MeshStandardMaterial({ color: C.cut, roughness: 0.9, transparent: true });
    const rim = wallsKnown(l) ? 2 * WALL : 0;
    this.base = new Mesh(new BoxGeometry(w + rim, d + rim, 0.1), side);
    this.base.position.set(this.mesh.position.x, this.mesh.position.y, -0.07);
    this.base.castShadow = this.base.receiveShadow = true;
    this.paint(l);
  }

  paint(l: LayoutView) {
    const { min, max } = l.bounds;
    const [w, d] = [max[0] - min[0], max[1] - min[1]];
    const px = Math.min(170, 2048 / Math.max(w, d));
    const canvas = document.createElement("canvas");
    canvas.width = Math.round(w * px);
    canvas.height = Math.round(d * px);
    const c = canvas.getContext("2d");
    if (!c) return;
    c.fillStyle = "#cdd5d2";
    c.fillRect(0, 0, canvas.width, canvas.height);
    // Metres from here on, y up.
    c.setTransform(px, 0, 0, -px, -min[0] * px, max[1] * px);
    this.speckle(c, l, w * d);
    c.strokeStyle = "rgba(70,90,84,.14)";
    c.lineWidth = Math.max(0.012, 1 / px);
    const joint = w > 30 ? 5 : w > 14 ? 4 : 2.5;
    c.beginPath();
    const stroke = (x0: number, y0: number, x1: number, y1: number) => {
      c.moveTo(x0, y0);
      c.lineTo(x1, y1);
    };
    for (let x = min[0] + joint; x < max[0]; x += joint) stroke(x, min[1], x, max[1]);
    for (let y = min[1] + joint; y < max[1]; y += joint) stroke(min[0], y, max[0], y);
    c.stroke();
    this.unseen(c, l, px);
    const trace = (o: Obb, grow: number) => {
      const p = corners({ ...o, half: [o.half[0] + grow, o.half[1] + grow] });
      c.beginPath();
      p.forEach(([x, y], i) => (i ? c.lineTo(x, y) : c.moveTo(x, y)));
      c.closePath();
    };
    // Soft dark rim where something stands on the floor.
    for (const s of l.stations) {
      if (s.kind === "pallet_spot") continue;
      for (const [grow, a] of [[0.22, 0.05], [0.14, 0.07], [0.07, 0.1], [0.02, 0.16]] as const) {
        trace(s.footprint, grow);
        c.lineJoin = "round";
        c.fillStyle = `rgba(38,54,50,${a})`;
        c.fill();
      }
    }
    // A pallet spot is only paint on the floor: white corner marks.
    for (const s of l.stations) {
      if (s.kind !== "pallet_spot") continue;
      trace(s.footprint, 0.1);
      c.fillStyle = "rgba(255,255,255,.55)";
      c.fill();
      c.lineWidth = 0.07;
      c.strokeStyle = "#ffffff";
      const [a, b] = [2 * (s.footprint.half[0] + 0.1), 2 * (s.footprint.half[1] + 0.1)];
      c.setLineDash([a * 0.24, a * 0.52, a * 0.24 + b * 0.24, b * 0.52, b * 0.24 + 0, 0]);
      c.stroke();
      c.setLineDash([]);
    }
    this.map?.dispose();
    const map = new CanvasTexture(canvas);
    map.colorSpace = SRGBColorSpace;
    map.anisotropy = 8;
    this.map = this.mesh.material.map = map;
    this.mesh.material.needsUpdate = true;
  }

  /** Concrete is never one flat colour. */
  private speckle(c: CanvasRenderingContext2D, l: LayoutView, area: number) {
    const { min, max } = l.bounds;
    let s = 7;
    const rand = () => (s = (s * 16807) % 2147483647) / 2147483647;
    for (let i = 0; i < 90; i++) {
      const r = Math.sqrt(area) * (0.03 + rand() * 0.09);
      const [x, y] = [min[0] + rand() * (max[0] - min[0]), min[1] + rand() * (max[1] - min[1])];
      const g = c.createRadialGradient(x, y, 0, x, y, r);
      const tone = rand() < 0.5 ? "255,255,250" : "120,136,128";
      g.addColorStop(0, `rgba(${tone},.10)`);
      g.addColorStop(1, `rgba(${tone},0)`);
      c.fillStyle = g;
      c.fillRect(x - r, y - r, 2 * r, 2 * r);
    }
  }

  /** Floor no camera saw is hatched: nobody knows what is there. */
  private unseen(c: CanvasRenderingContext2D, l: LayoutView, px: number) {
    if (l.unknown_strips.length === 0) return;
    c.save();
    c.beginPath();
    for (const [x0, y, x1] of l.unknown_strips) c.rect(x0, y - l.cell_m / 2, x1 - x0, l.cell_m);
    c.clip();
    c.fillStyle = "#b9c4bd";
    const { min, max } = l.bounds;
    c.fillRect(min[0], min[1], max[0] - min[0], max[1] - min[1]);
    c.strokeStyle = "#7f938a";
    c.lineWidth = Math.max(0.05, 2.5 / px);
    c.beginPath();
    const reach = max[1] - min[1];
    for (let x = min[0] - reach; x < max[0]; x += Math.max(0.22, 9 / px)) {
      c.moveTo(x, min[1]);
      c.lineTo(x + reach, max[1]);
    }
    c.stroke();
    c.restore();
  }

  fade(k: number) {
    this.mesh.material.opacity = this.base.material.opacity = k;
  }

  dispose() {
    this.map?.dispose();
    for (const m of [this.mesh, this.base]) {
      m.removeFromParent();
      m.geometry.dispose();
      m.material.dispose();
    }
  }
}
