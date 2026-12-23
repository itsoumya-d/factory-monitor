import {
  BufferAttribute,
  BufferGeometry,
  CanvasTexture,
  Group,
  Mesh,
  MeshBasicMaterial,
  type MeshStandardMaterial,
  PlaneGeometry,
  RepeatWrapping,
  SRGBColorSpace,
} from "three";
import { rounded } from "../floor";
import type { ChargerSite, P2 } from "../types";
import { Kit } from "./kit";
import { PAINT as C } from "./palette";

function paint(w: number, h: number, draw: (c: CanvasRenderingContext2D) => void): CanvasTexture {
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = h;
  const c = canvas.getContext("2d");
  if (c) draw(c);
  const map = new CanvasTexture(canvas);
  map.colorSpace = SRGBColorSpace;
  map.anisotropy = 8;
  return map;
}

/** Floor paint shared by all lanes, zones and chargers. */
export class FloorPaint {
  /** Arrows that run along the middle of a lane. */
  private readonly arrows = paint(128, 128, (c) => {
    c.fillStyle = C.robot;
    c.beginPath();
    c.moveTo(18, 14);
    c.lineTo(66, 64);
    c.lineTo(18, 114);
    c.lineTo(54, 114);
    c.lineTo(104, 64);
    c.lineTo(54, 14);
    c.fill();
  });
  private readonly field = paint(128, 128, (c) => {
    const shape = () => {
      c.beginPath();
      c.moveTo(0, 6);
      c.lineTo(66, 6);
      c.quadraticCurveTo(122, 8, 122, 64);
      c.quadraticCurveTo(122, 120, 66, 122);
      c.lineTo(0, 122);
      c.closePath();
    };
    shape();
    c.fillStyle = "rgba(255,255,255,.45)";
    c.fill();
    c.strokeStyle = "#fff";
    c.lineWidth = 8;
    c.stroke();
  });
  private readonly dock = paint(192, 128, (c) => {
    c.strokeStyle = C.robot;
    c.lineWidth = 9;
    c.setLineDash([26, 14]);
    c.strokeRect(5, 5, 182, 118);
    c.fillStyle = "rgba(255,90,31,.16)";
    c.fillRect(5, 5, 182, 118);
    c.fillStyle = C.robot;
    c.beginPath();
    c.moveTo(104, 26);
    c.lineTo(72, 72);
    c.lineTo(94, 72);
    c.lineTo(84, 104);
    c.lineTo(122, 56);
    c.lineTo(98, 56);
    c.closePath();
    c.fill();
  });
  readonly arrow: MeshBasicMaterial;
  readonly calm: MeshBasicMaterial;
  readonly stop: MeshBasicMaterial;
  readonly pad: MeshBasicMaterial;

  constructor() {
    this.arrows.wrapS = RepeatWrapping;
    const flat = { transparent: true, depthWrite: false, polygonOffset: true, polygonOffsetFactor: -2, polygonOffsetUnits: -2, toneMapped: false };
    this.arrow = new MeshBasicMaterial({ ...flat, map: this.arrows });
    this.calm = new MeshBasicMaterial({ ...flat, map: this.field, color: C.robot, opacity: 0.55 });
    this.stop = new MeshBasicMaterial({ ...flat, map: this.field, color: C.stop, opacity: 1 });
    this.pad = new MeshBasicMaterial({ ...flat, map: this.dock });
  }

  /** Lets the arrows run along the lanes. */
  run(dt: number) {
    this.arrows.offset.x = (this.arrows.offset.x - dt * 0.9) % 1;
  }

  dispose() {
    for (const t of [this.arrows, this.field, this.dock]) t.dispose();
    for (const m of [this.arrow, this.calm, this.stop, this.pad]) m.dispose();
  }
}

/** Arrows along a way, so that one sees where it goes. */
function arrowMesh(points: P2[], wide: number, floor: FloorPaint, z: number): Mesh {
  const p = rounded(points, wide * 2);
  const pos: number[] = [];
  const uv: number[] = [];
  let along = 0;
  p.forEach((q, i) => {
    const [a, b] = [p[Math.max(0, i - 1)], p[Math.min(p.length - 1, i + 1)]];
    const len = Math.hypot(b[0] - a[0], b[1] - a[1]) || 1;
    const [nx, ny] = [-(b[1] - a[1]) / len, (b[0] - a[0]) / len];
    if (i > 0) along += Math.hypot(q[0] - p[i - 1][0], q[1] - p[i - 1][1]);
    for (const s of [1, -1]) {
      pos.push(q[0] + (s * nx * wide) / 2, q[1] + (s * ny * wide) / 2, z);
      uv.push(along / (wide * 1.7), s > 0 ? 1 : 0);
    }
  });
  const index: number[] = [];
  for (let i = 0; i < p.length - 1; i++) index.push(2 * i, 2 * i + 1, 2 * i + 2, 2 * i + 1, 2 * i + 3, 2 * i + 2);
  const g = new BufferGeometry();
  g.setAttribute("position", new BufferAttribute(new Float32Array(pos), 3));
  g.setAttribute("uv", new BufferAttribute(new Float32Array(uv), 2));
  g.setIndex(index);
  const m = new Mesh(g, floor.arrow);
  m.renderOrder = 2;
  return m;
}

/** A lane painted on the floor, exactly as wide as the robot needs. */
export function laneMesh(points: P2[], width: number, arrow: number, floor: FloorPaint, z: number): Group {
  const p = rounded(points, width * 0.5);
  const pad = width / 2 + 0.05;
  const [x0, x1] = [Math.min(...p.map((q) => q[0])) - pad, Math.max(...p.map((q) => q[0])) + pad];
  const [y0, y1] = [Math.min(...p.map((q) => q[1])) - pad, Math.max(...p.map((q) => q[1])) + pad];
  const px = Math.min(90, 1400 / Math.max(x1 - x0, y1 - y0));
  const map = paint(Math.ceil((x1 - x0) * px), Math.ceil((y1 - y0) * px), (c) => {
    c.setTransform(px, 0, 0, -px, -x0 * px, y1 * px);
    c.lineJoin = c.lineCap = "round";
    c.beginPath();
    p.forEach(([x, y], i) => (i ? c.lineTo(x, y) : c.moveTo(x, y)));
    const edge = Math.max(0.05, 2.2 / px);
    c.strokeStyle = C.robot;
    c.lineWidth = width;
    c.stroke();
    c.globalCompositeOperation = "destination-out";
    c.lineWidth = width - 2 * edge;
    c.stroke();
    c.globalCompositeOperation = "source-over";
    c.strokeStyle = "rgba(255,90,31,.2)";
    c.stroke();
  });
  const paintOn = new MeshBasicMaterial({ map, transparent: true, depthWrite: false, polygonOffset: true, polygonOffsetFactor: -1, polygonOffsetUnits: -1, toneMapped: false });
  const quad = new Mesh(new PlaneGeometry(x1 - x0, y1 - y0), paintOn);
  quad.position.set((x0 + x1) / 2, (y0 + y1) / 2, z);
  quad.renderOrder = 1;
  const g = new Group();
  g.add(quad, arrowMesh(points, arrow, floor, z + 0.004));
  g.userData.dispose = () => {
    map.dispose();
    paintOn.dispose();
  };
  g.userData.paint = paintOn;
  return g;
}

/** A charging station: the post at the wall and the marked floor in front of it. */
export function chargerModel(c: ChargerSite, robot: P2, floor: FloorPaint, material: MeshStandardMaterial): Group {
  const g = new Group();
  const k = new Kit();
  k.box(-0.14, 0, 0, 0.24, 0.62, 0.95, C.robot, 0.05);
  k.box(-0.268, 0, 0.52, 0.012, 0.4, 0.3, C.ink, 0.004);
  k.box(-0.3, 0, 0.14, 0.1, 0.34, 0.14, C.ink, 0.02);
  k.box(-0.277, 0, 0.6, 0.008, 0.1, 0.14, C.white, 0.002);
  const post = new Mesh(k.build(), material);
  post.castShadow = post.receiveShadow = true;
  const deep = robot[0] + 0.3;
  const pad = new Mesh(new PlaneGeometry(deep, robot[1] + 0.25), floor.pad);
  pad.position.set(-0.28 - deep / 2, 0, 0.014);
  g.add(post, pad);
  g.position.set(c.position[0], c.position[1], 0);
  g.rotation.z = c.yaw;
  return g;
}
