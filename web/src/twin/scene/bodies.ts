import {
  BufferGeometry,
  DynamicDrawUsage,
  Group,
  InstancedMesh,
  Matrix4,
  Mesh,
  type MeshStandardMaterial,
  Quaternion,
  Vector3,
} from "three";
import { palletSlots } from "../cell";
import { linkPoses, movingJoints } from "../kinematics";
import type { Load, P2, P3, RobotConcept, RobotSpec } from "../types";
import { Kit } from "./kit";
import { bottlePack, carton, pallet } from "./machines";
import { PAINT as C } from "./palette";

/** Robots carry and stack these. The demo lines handle packs of bottles, others cartons. */
export type Goods = "bottles" | "carton";

export function goodsOf(label: string, load: Load): Goods {
  const [l, w] = load.size_m;
  return /case|bottle|pack/i.test(label) && l < 0.6 && w < 0.5 ? "bottles" : "carton";
}

export function drawItem(k: Kit, goods: Goods, size: P3, x = 0, y = 0, z = 0) {
  if (goods === "bottles") bottlePack(k, x, y, z, 0, size);
  else carton(k, x, y, z, ...size);
}

/** What rides on a robot: one box, or a finished pallet. Its origin is the underside. */
export function loadGeometry(size: P3, stacked?: { item: Load; goods: Goods }): BufferGeometry {
  const k = new Kit();
  const [l, w, h] = size;
  if (l >= 0.95 && w >= 0.75) {
    pallet(k, l, w, 0.16);
    if (stacked) {
      const slots = palletSlots([l, w], stacked.item, h);
      const top = Math.max(...slots.map((s) => s[2]));
      const [a, b, c] = stacked.item.size_m;
      for (const [x, y, z, yaw] of slots) {
        const turned = Math.abs(yaw) > 0.1;
        // Caps are only seen on the top layer.
        if (stacked.goods === "bottles" && z > top - 0.01) bottlePack(k, x, y, z, yaw, [a, b, c]);
        else if (stacked.goods === "bottles") k.box(x, y, z, (turned ? b : a) * 0.97, (turned ? a : b) * 0.97, c * 0.96, C.water, 0.02);
        else carton(k, x, y, z, turned ? b : a, turned ? a : b, c);
      }
    } else k.box(0, 0, 0.16, l * 0.95, w * 0.95, Math.max(0.1, h - 0.16), C.film, 0.03);
  } else {
    carton(k, 0, 0, 0, l, w, h);
  }
  return k.build();
}

export interface MobileShape {
  geometry: BufferGeometry;
  /** Where the underside of the load sits. */
  deck: P3;
}

/** A mobile robot as big as its maker says, in the look of its class. Front is +x. */
export function mobileShape(kind: string, l: number, w: number, h: number): MobileShape {
  const k = new Kit();
  if (/forklift|pallet_truck/.test(kind)) {
    const forks = Math.min(1.2, l * 0.45);
    const body = l - forks;
    const back = -l / 2 + body / 2;
    const front = l / 2 - forks;
    const low = kind.includes("pallet_truck") ? h * 0.55 : 0.95;
    k.box(back - 0.05, 0, 0.09, body - 0.1, w * 0.92, low - 0.09, C.robot, 0.07);
    k.box(back - 0.05, 0, 0.05, body - 0.16, w * 0.94, 0.12, C.ink, 0.02);
    k.box(-l / 2 + 0.32, 0, low, 0.5, w * 0.7, 0.16, C.robotDark, 0.04);
    // Mast and roof guard up to the full height.
    for (const s of [-1, 1]) {
      k.box(front - 0.12, s * w * 0.3, 0.06, 0.12, 0.09, h - 0.06, C.ink, 0.015);
      k.box(front - 0.02, s * w * 0.2, 0.06, 0.05, 0.05, h * 0.78, C.steelDark, 0.01);
    }
    for (const z of [0.4, h * 0.5, h - 0.12]) k.box(front - 0.12, 0, z, 0.08, w * 0.6, 0.09, C.ink, 0.01);
    k.box(front + 0.03, 0, 0.1, 0.05, w * 0.7, 0.42, C.ink, 0.01);
    k.box(back - body * 0.1, 0, h - 0.07, body * 0.72, w * 0.8, 0.07, C.robotDark, 0.02);
    for (const s of [-1, 1]) k.box(-l / 2 + 0.25, s * w * 0.34, low, 0.07, 0.07, h - low, C.ink, 0.012);
    for (const s of [-1, 1]) k.box(front + forks / 2, s * 0.27, 0.03, forks, 0.13, 0.06, C.steelDark, 0.012);
    for (const [x, r] of [[-l / 2 + 0.34, 0.17], [front - 0.14, 0.15]] as const) {
      for (const s of [-1, 1]) k.rod(x, s * (w / 2 - 0.09), r, r, 0.14, "y", C.rubber, 18);
    }
    for (const s of [-1, 1]) k.cyl(front - 0.1, s * (w / 2 - 0.07), 0.2, 0.06, 0.1, C.ink, 14);
    k.box(-l / 2 + 0.02, 0, 0.62, 0.02, w * 0.5, 0.05, C.white, 0.004);
    return { geometry: k.build(), deck: [l / 2 - 0.6, 0, 0.1] };
  }
  if (kind === "floor_scrubber") {
    k.box(-l * 0.05, 0, 0.12, l * 0.82, w * 0.9, h * 0.62, C.robot, 0.09);
    k.box(-l * 0.32, 0, h * 0.7, l * 0.24, w * 0.7, h * 0.3, C.robotDark, 0.05);
    k.box(l * 0.36, 0, 0.02, l * 0.24, w, 0.16, C.ink, 0.04);
    for (const s of [-1, 1]) k.rod(-l * 0.25, s * w * 0.4, 0.13, 0.13, 0.07, "y", C.rubber, 18);
    return { geometry: k.build(), deck: [0, 0, h] };
  }
  const column = kind === "amr_low_cost" && h > 0.8;
  const low = column ? 0.3 : h;
  k.box(0, 0, 0.035, l * 0.97, w * 0.97, low * 0.42, C.ink, 0.05);
  k.box(0, 0, 0.035 + low * 0.36, l, w, low * 0.5, C.robot, Math.min(0.06, low * 0.2));
  k.box(0, 0, low * 0.89 + 0.02, l * 0.9, w * 0.88, low * 0.11 - 0.02, C.ink, 0.01);
  // Light strips front and back, a scanner on two corners.
  for (const s of [-1, 1]) k.box(s * (l / 2 - 0.004), 0, low * 0.52, 0.016, w * 0.62, 0.035, C.white, 0.004);
  for (const s of [-1, 1]) k.cyl(s * (l / 2 - 0.06), s * (w / 2 - 0.06), low * 0.2, 0.05, low * 0.22, C.steelDark, 14);
  for (const x of [-0.3, 0, 0.3]) for (const s of [-1, 1]) k.rod(x * l, s * (w / 2 - 0.05), 0.06, 0.06, 0.05, "y", C.rubber, 12);
  if (column) {
    k.box(-l / 2 + 0.06, 0, low, 0.07, w * 0.8, h - low, C.ink, 0.02);
    k.box(-l / 2 + 0.1, 0, h - 0.24, 0.03, w * 0.5, 0.2, C.water, 0.005);
  }
  return { geometry: k.build(), deck: [0, 0, low] };
}

export function shapeOf(spec: RobotSpec | undefined, size: P2, height: number | null): MobileShape {
  return mobileShape(spec?.class ?? "amr", size[0], size[1], height ?? 0.35);
}

/** A person as in an architect's model: plain, a head taller than the machines' belts. */
export function personGeometry(): BufferGeometry {
  const k = new Kit();
  for (const s of [-1, 1]) {
    k.lathe(0, s * 0.09, 0, [[0.06, 0], [0.065, 0.06], [0.07, 0.8], [0, 0.8]], C.cloth, 12);
    k.box(0.05, s * 0.09, 0, 0.24, 0.1, 0.08, C.ink, 0.03);
    k.beam([0, s * 0.21, 1.36], [0.05, s * 0.25, 0.84], 0.075, 0.075, C.vest);
  }
  k.lathe(0, 0, 0.76, [[0.13, 0], [0.16, 0.12], [0.19, 0.55], [0.13, 0.66], [0.05, 0.7], [0, 0.7]], C.vest, 16);
  k.lathe(0, 0, 0, [[0.05, 1.42], [0.055, 1.5], [0.1, 1.56], [0.105, 1.64], [0.07, 1.72], [0, 1.74]], C.skin, 16);
  k.lathe(0, 0, 0, [[0.125, 1.64], [0.12, 1.68], [0.085, 1.75], [0, 1.77]], C.board, 16);
  return k.build();
}

const ROLE: Record<string, string> = {
  frame: "#46565a",
  drive: C.ink,
  arm: C.robot,
  gripper: C.steel,
  sensor: C.petrol,
  battery: C.exit,
};

/** The made-to-measure robot, from the engine's own drawing, with joints that move. */
export class ConceptModel extends Group {
  private readonly links = new Map<string, Group>();
  private readonly geometries: BufferGeometry[] = [];
  /** Link that holds the item, and the height of the grip face in it. */
  readonly tool: Group | null;

  constructor(
    readonly concept: RobotConcept,
    paint: MeshStandardMaterial,
    see?: MeshStandardMaterial,
  ) {
    super();
    for (const link of concept.links) {
      const g = new Group();
      g.name = link.name;
      const [k, shell] = [new Kit(), new Kit()];
      for (const v of link.visuals) {
        const color = concept.mobile && v.role === "frame" ? C.robot : (ROLE[v.role] ?? C.steel);
        const turned = new Matrix4().makeTranslation(...v.at);
        const [roll, pitch, yaw] = v.rpy ?? [0, 0, 0];
        turned.multiply(new Matrix4().makeRotationZ(yaw)).multiply(new Matrix4().makeRotationY(pitch)).multiply(new Matrix4().makeRotationX(roll));
        // The body of a cart hides its battery and wheels, so it can be drawn see-through.
        const into = see && concept.mobile && v.role === "frame" && link.name === "chassis" ? shell : k;
        into.frame(turned);
        if (v.shape.shape === "box") {
          const [a, b, c] = v.shape.size;
          into.box(0, 0, -c / 2, a, b, c, color, Math.min(0.02, Math.min(a, b, c) * 0.2));
        } else {
          into.cyl(0, 0, -v.shape.length / 2, v.shape.radius, v.shape.length, color, 28);
        }
      }
      for (const [kit, m] of [[k, paint], [shell, see]] as const) {
        if (kit.empty || !m) continue;
        const geometry = kit.build();
        this.geometries.push(geometry);
        const mesh = new Mesh(geometry, m);
        mesh.castShadow = mesh.receiveShadow = m === paint;
        g.add(mesh);
      }
      this.links.set(link.name, g);
      this.add(g);
    }
    this.tool = this.links.get("tool") ?? this.links.get("deck") ?? null;
    this.pose(movingJoints(concept).map((j) => (j.lower > 0 ? j.lower : 0)));
  }

  pose(q: readonly number[]) {
    const m = new Matrix4();
    for (const [name, { xyz, r }] of linkPoses(this.concept, q)) {
      const g = this.links.get(name);
      if (!g) continue;
      m.set(r[0], r[1], r[2], 0, r[3], r[4], r[5], 0, r[6], r[7], r[8], 0, 0, 0, 0, 1);
      g.quaternion.setFromRotationMatrix(m);
      g.position.set(...xyz);
    }
  }

  dispose() {
    this.removeFromParent();
    for (const g of this.geometries) g.dispose();
  }
}

const UP = new Vector3(0, 0, 1);
const SIDE = new Vector3(0, 1, 0);

/**
 * A bought six-axis arm. Its maker's joints are not in the engine, so this only shows
 * where the item is on its way: two links that bend to reach the point they are given.
 */
export class ArmModel extends Group {
  private readonly turret: Mesh;
  private readonly upper: Mesh;
  private readonly fore: Mesh;
  private readonly hand: Mesh;
  readonly tool = new Group();
  private readonly half: number;
  private readonly shoulder: number;
  private readonly q = new Quaternion();

  constructor(reach: number, stand: number, paint: MeshStandardMaterial) {
    super();
    const t = Math.min(0.11, 0.055 + reach * 0.025);
    this.half = reach * 0.52;
    this.shoulder = stand + t * 2.2;
    const mesh = (k: Kit) => {
      const m = new Mesh(k.build(), paint);
      m.castShadow = m.receiveShadow = true;
      return m;
    };
    const base = new Kit();
    base.box(0, 0, 0, 0.6, 0.6, 0.03, C.ink, 0.006);
    base.box(0, 0, 0.03, 0.26, 0.26, Math.max(0.02, stand - 0.03), C.steelDark, 0.02);
    this.add(mesh(base));
    this.turret = mesh(new Kit().cyl(0, 0, stand, t * 1.05, t * 1.6, C.ink, 24).rod(0, 0, this.shoulder, t, t * 3.1, "y", C.robotDark, 24));
    // Links along +x from their joint, side by side like on a real arm.
    this.upper = mesh(new Kit().rod(0, t * 1.55, 0, t * 0.98, t * 1.1, "y", C.robotDark, 24).beam([0, t * 1.55, 0], [this.half, t * 1.55, 0], t * 1.3, t * 1.3, C.robot).rod(this.half, t * 0.9, 0, t * 0.9, t * 2.4, "y", C.robotDark, 24));
    this.fore = mesh(new Kit().beam([0, 0, 0], [this.half, 0, 0], t * 1.1, t * 1.1, C.robot).rod(this.half, 0, 0, t * 0.75, t * 1.8, "y", C.robotDark, 20));
    const hand = new Kit();
    hand.cyl(0, 0, -t * 1.9, t * 0.55, t * 2, C.ink, 18);
    hand.box(0, 0, -t * 1.9 - 0.05, 0.3, 0.22, 0.05, C.steel, 0.01);
    this.hand = mesh(hand);
    this.tool.position.z = -t * 1.9 - 0.05;
    this.hand.add(this.tool);
    this.add(this.turret, this.upper, this.fore, this.hand);
  }

  /** Puts the gripper's face at (x, y, z) in the frame of the base. */
  reach(x: number, y: number, z: number, yaw: number) {
    const az = Math.atan2(y, x);
    const wrist = z - this.tool.position.z;
    const out = Math.hypot(x, y);
    const [h, up] = [this.half, wrist - this.shoulder];
    const d = Math.min(Math.hypot(out, up), 2 * h - 0.001);
    const lift = Math.atan2(up, out);
    const bend = Math.acos(Math.min(1, d / (2 * h)));
    const [a, b] = [lift + bend, lift - bend];
    this.turret.quaternion.setFromAxisAngle(UP, az);
    this.aim(this.upper, az, a);
    this.upper.position.set(0, 0, this.shoulder);
    this.aim(this.fore, az, b);
    const flat = h * Math.cos(a);
    this.fore.position.set(flat * Math.cos(az), flat * Math.sin(az), this.shoulder + h * Math.sin(a));
    const end = flat + h * Math.cos(b);
    this.hand.position.set(end * Math.cos(az), end * Math.sin(az), this.fore.position.z + h * Math.sin(b));
    this.hand.quaternion.setFromAxisAngle(UP, yaw);
  }

  private aim(m: Mesh, az: number, up: number) {
    m.quaternion.setFromAxisAngle(UP, az);
    this.q.setFromAxisAngle(SIDE, -up);
    m.quaternion.multiply(this.q);
  }

  dispose() {
    this.removeFromParent();
    this.traverse((o) => (o as Mesh).geometry?.dispose());
  }
}

/** The items on one pallet that is being filled. */
export class PalletStack extends Group {
  private readonly items: InstancedMesh;
  private readonly wood: Mesh;
  private shown = -1;

  constructor(palletSize: P2, item: Load, stack: number, goods: Goods, paint: MeshStandardMaterial) {
    super();
    const w = new Kit();
    pallet(w, palletSize[0], palletSize[1], 0.16);
    this.wood = new Mesh(w.build(), paint);
    this.wood.castShadow = this.wood.receiveShadow = true;
    const k = new Kit();
    drawItem(k, goods, item.size_m);
    const slots = palletSlots(palletSize, item, stack);
    this.items = new InstancedMesh(k.build(), paint, Math.max(1, slots.length));
    this.items.instanceMatrix.setUsage(DynamicDrawUsage);
    this.items.castShadow = this.items.receiveShadow = true;
    this.items.frustumCulled = false;
    slots.forEach(([x, y, z, yaw], i) => this.items.setMatrixAt(i, new Matrix4().makeRotationZ(yaw).setPosition(x, y, z)));
    this.add(this.wood, this.items);
    this.fill(0);
  }

  /** Returns whether anything changed. */
  fill(n: number, there = true): boolean {
    const key = there ? n : -2;
    if (key === this.shown) return false;
    this.shown = key;
    this.wood.visible = there;
    this.items.count = there ? n : 0;
    return true;
  }

  dispose() {
    this.removeFromParent();
    this.wood.geometry.dispose();
    this.items.geometry.dispose();
    this.items.dispose();
  }
}
