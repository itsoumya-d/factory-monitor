import {
  Group,
  InstancedMesh,
  Matrix4,
  Mesh,
  MeshBasicMaterial,
  PlaneGeometry,
  RingGeometry,
  type Object3D,
} from "three";
import { guessHandover, type HandoverGuess, palletSlots } from "../cell";
import { linkPoses } from "../kinematics";
import { arrivedBy, emptyMoment, gripTimes, type Moment, sampleTrack, takenBefore, type Track } from "../track";
import { type Cast, type JobKind, type P2, type P3, ROBOT_STATE, type RobotConcept, type TwinState } from "../types";
import { ArmModel, ConceptModel, drawItem, type Goods, goodsOf, loadGeometry, PalletStack, personGeometry, shapeOf } from "./bodies";
import { Kit } from "./kit";
import type { FloorPaint } from "./lanes";
import type { Label } from "./labels";
import { PAINT as C } from "./palette";
import type { Stage } from "./stage";

type Palletise = Extract<JobKind, { kind: "palletise" }>;

/** Clear floor a moving robot watches in front of it, as in the planner's physics. */
const watched = (v: number) => 0.208 + 0.428 * v + 0.42 * v * v;

interface Rover {
  group: Group;
  load: Mesh;
  field: Mesh;
  half: P2;
  label: Label;
  battery: HTMLElement;
  shown: number;
  name: string;
  stop: Label;
}

interface Hand {
  job: string;
  concept: ConceptModel | null;
  arm: ArmModel | null;
  base: P3;
  item: Mesh;
  hand: HandoverGuess | null;
  /** Table and waiting goods, placed at the pick point. */
  stand: Group;
  every: number;
  pallet: number;
  slots: [number, number, number, number][];
  queue: InstancedMesh | null;
  waiting: number;
  label: Label;
  grips: number[];
  /** Items gripped before the recorded stretch. */
  before: number;
}

const smooth = (k: number) => {
  const c = Math.min(Math.max(k, 0), 1);
  return c * c * (3 - 2 * c);
};

const QUEUE = 4;

/** Everything that moves: robots, people, goods. */
export class Crew extends Group {
  private rovers: Rover[] = [];
  private hands: Hand[] = [];
  private stacks: PalletStack[] = [];
  private people: Group[] = [];
  private walk: { x: number; y: number; yaw: number }[] = [];
  private readonly ring: Mesh;
  private readonly trash: { dispose(): void }[] = [];
  /** Called when a robot or arm is tapped. */
  /** What a finger can hit. `body` is the part that moves about. */
  readonly targets: { mesh: Mesh; jobs: string[]; body: Object3D; tall: number }[] = [];

  constructor(
    private readonly stage: Stage,
    private readonly floor: FloorPaint,
    private readonly cast: Cast,
    state: TwinState,
    onTap: (job: string, body: Object3D, tall: number) => void,
  ) {
    super();
    const paint = stage.materials.matte;
    const jobs = new Map(state.brief.jobs.map((j) => [j.id, j]));
    const stacking = state.brief.jobs.map((j) => j.kind).filter((k): k is Palletise => k.kind === "palletise");
    const flat = new PlaneGeometry(1, 1);
    this.trash.push(flat);

    for (const m of cast.mobiles) {
      const group = new Group();
      const concept = state.proposal?.assignments.map((a) => a.concept).find((c) => c?.id === m.robot_id);
      const spec = state.robots?.find((r) => r.id === m.robot_id);
      let deck: P3;
      let target: Mesh | null = null;
      if (concept) {
        const model = new ConceptModel(concept, paint);
        group.add(model);
        this.trash.push(model);
        deck = [0, 0, concept.envelope_m[2]];
        target = new Mesh(new Kit().box(0, 0, 0, m.size_m[0], m.size_m[1], concept.envelope_m[2], C.ink).build(), paint);
        target.visible = false;
        group.add(target);
      } else {
        const shape = shapeOf(spec, m.size_m, m.height_m);
        target = new Mesh(shape.geometry, paint);
        target.castShadow = target.receiveShadow = true;
        group.add(target);
        deck = shape.deck;
      }
      this.trash.push(target.geometry);
      const tall = Math.max(m.height_m ?? 0.4, deck[2]);
      this.targets.push({ mesh: target, jobs: m.job_ids, body: group, tall });
      const packed = stacking.find((k) => Math.abs(k.stack_height_m - m.load_m[2]) < 0.05 && m.load_m[0] > 0.95);
      const goods: Goods = packed ? goodsOf(state.brief.jobs.find((j) => j.kind === packed)?.label ?? "", packed.item) : "carton";
      const load = new Mesh(loadGeometry(m.load_m, packed ? { item: packed.item, goods } : undefined), paint);
      load.castShadow = load.receiveShadow = true;
      load.position.set(...deck);
      load.visible = false;
      this.trash.push(load.geometry);
      group.add(load);
      const field = new Mesh(flat, floor.calm);
      field.renderOrder = 2;
      field.visible = false;
      group.add(field);
      this.add(group);

      const chip = document.createElement("button");
      chip.type = "button";
      chip.className = "tw-robot";
      const icon = document.createElement("i");
      icon.setAttribute("aria-hidden", "true");
      const battery = document.createElement("b");
      chip.append(icon, battery);
      chip.addEventListener("click", () => onTap(m.job_ids[0], group, tall));
      const top = tall;
      const label = stage.labels.add({ el: chip, at: [0, 0, top], rank: 60, lift: 8 });
      const sign = document.createElement("div");
      sign.className = "tw-stop";
      sign.textContent = "Stop. Person ahead.";
      const stop = stage.labels.add({ el: sign, at: [0, 0, top], rank: 100, keep: true, lift: 12, hidden: true });
      this.rovers.push({ group, load, field, half: [m.size_m[0] / 2, Math.max(m.size_m[1], m.load_m[1]) / 2], label, battery, shown: 0, name: spec ? spec.model.replace(/ \(.*| Pallet Jack.*/, "") : "Your cart", stop });
    }

    cast.pallets.forEach((p) => {
      const k = stacking.find((s) => s.pallet_station === p.station);
      const spot = state.layout.stations.find((s) => s.id === p.station);
      if (!k || !spot) return;
      const goods = goodsOf([...jobs.values()].find((j) => j.kind === k)?.label ?? "", k.item);
      const stack = new PalletStack(k.pallet_m, k.item, k.stack_height_m, goods, paint);
      stack.position.set(spot.footprint.center[0], spot.footprint.center[1], 0);
      stack.rotation.z = spot.footprint.yaw;
      this.stacks.push(stack);
      this.trash.push(stack);
      this.add(stack);
    });

    for (const a of cast.arms) {
      const job = jobs.get(a.job_id);
      if (!job || (job.kind.kind !== "palletise" && job.kind.kind !== "tend")) continue;
      const k = job.kind;
      const goods = goodsOf(job.label, k.item);
      const itemKit = new Kit();
      drawItem(itemKit, goods, k.item.size_m, 0, 0, -k.item.size_m[2]);
      const item = new Mesh(itemKit.build(), paint);
      item.castShadow = true;
      item.visible = false;
      this.trash.push(item.geometry);
      const concept = a.joints > 0 ? state.proposal?.assignments.find((x) => x.job_id === a.job_id)?.concept : null;
      const spec = state.robots?.find((r) => r.id === a.robot_id);
      const hand = guessHandover(job, a.base, state.layout);
      const slots = k.kind === "palletise" ? palletSlots(k.pallet_m, k.item, k.stack_height_m) : [];
      let model: ConceptModel | null = null;
      let arm: ArmModel | null = null;
      if (concept) {
        model = new ConceptModel(concept, paint);
        model.tool?.add(item);
        this.trash.push(model);
      } else {
        const heights = [hand?.pick[2] ?? 1, hand?.drop[2] ?? 1, k.kind === "palletise" ? k.stack_height_m : 1];
        const stand = Math.max(0.1, (Math.min(...heights) + Math.max(...heights)) / 2 - 0.35);
        arm = new ArmModel((spec?.reach_mm ?? 1500) / 1000, stand, paint);
        arm.tool.add(item);
        this.trash.push(arm);
      }
      const body = (model ?? arm)!;
      body.position.set(a.base[0], a.base[1], 0);
      body.rotation.z = a.base[2];
      this.add(body);
      body.traverse((o) => {
        if ((o as Mesh).isMesh) this.targets.push({ mesh: o as Mesh, jobs: [a.job_id], body, tall: 1.8 });
      });
      let queue: InstancedMesh | null = null;
      const stand = new Group();
      this.add(stand);
      if (hand) {
        stand.position.set(hand.pick[0], hand.pick[1], 0);
        const q = new Kit();
        drawItem(q, goods, k.item.size_m);
        queue = new InstancedMesh(q.build(), paint, QUEUE);
        queue.castShadow = queue.receiveShadow = true;
        queue.frustumCulled = false;
        queue.count = 0;
        stand.add(queue);
        this.trash.push(queue.geometry, queue);
        this.table(stand, hand, k.item.size_m, k.kind === "palletise" ? QUEUE : 1, state, k.kind === "palletise" ? k.pick_station : k.station);
        const step = k.item.size_m[1] + 0.05;
        const [ux, uy] = this.queueWay(hand, state);
        for (let i = 0; i < QUEUE; i++) {
          queue.setMatrixAt(
            i,
            new Matrix4().makeRotationZ(hand.out).setPosition(ux * step * i, uy * step * i, hand.pick[2] - k.item.size_m[2]),
          );
        }
        if (k.kind === "tend") this.tray(hand, k.item.size_m);
      }
      const chip = document.createElement("div");
      chip.className = "tw-queue";
      const label = stage.labels.add({ el: chip, at: hand ? [hand.pick[0], hand.pick[1], hand.pick[2] + 0.05] : [a.base[0], a.base[1], 1.6], rank: 55, hidden: true });
      this.hands.push({
        job: a.job_id,
        concept: model,
        arm,
        base: a.base,
        item,
        hand,
        stand,
        every: k.kind === "palletise" ? 60 / k.items_per_min : 3600 / k.cycles_per_h,
        pallet: k.kind === "palletise" ? cast.pallets.findIndex((p) => p.station === k.pallet_station) : -1,
        slots: slots.map(([x, y, z, yaw]) => {
          const spot = state.layout.stations.find((s) => k.kind === "palletise" && s.id === k.pallet_station)!.footprint;
          const [s, c] = [Math.sin(spot.yaw), Math.cos(spot.yaw)];
          return [spot.center[0] + c * x - s * y, spot.center[1] + s * x + c * y, z + k.item.size_m[2], spot.yaw + yaw];
        }),
        queue,
        waiting: -1,
        label,
        grips: [],
        before: 0,
      });
    }

    const person = personGeometry();
    this.trash.push(person);
    for (let i = 0; i < cast.people; i++) {
      const g = new Group();
      const m = new Mesh(person, paint);
      m.castShadow = true;
      g.add(m);
      g.visible = false;
      this.people.push(g);
      this.walk.push({ x: 0, y: 0, yaw: i });
      this.add(g);
    }
    const ring = new RingGeometry(0.42, 0.56, 40);
    const red = new MeshBasicMaterial({ color: C.stop, transparent: true, depthWrite: false, toneMapped: false });
    this.ring = new Mesh(ring, red);
    this.ring.position.z = 0.02;
    this.ring.visible = false;
    this.add(this.ring);
    this.trash.push(ring, red);
  }

  /** Goods wait in a row along the machine, on the side with more room. */
  private queueWay(h: HandoverGuess, state: TwinState): P2 {
    const along: P2 = [-Math.sin(h.out), Math.cos(h.out)];
    const { min, max } = state.layout.bounds;
    const room = (s: number) => {
      const p: P2 = [h.pick[0] + s * along[0] * 1.2, h.pick[1] + s * along[1] * 1.2];
      const wall = Math.min(p[0] - min[0], max[0] - p[0], p[1] - min[1], max[1] - p[1]);
      return Math.min(wall, Math.hypot(p[0] - h.drop[0], p[1] - h.drop[1]));
    };
    return room(1) >= room(-1) ? along : [-along[0], -along[1]];
  }

  /** The short roller table that the plan asks for at the outlet. */
  private table(into: Group, h: HandoverGuess, item: P3, places: number, state: TwinState, station: string) {
    const s = state.layout.stations.find((x) => x.id === station);
    if (!s || s.height_m <= (s.work_height_m ?? 0.9) + 0.15) return;
    const top = h.pick[2] - item[2];
    const length = places * (item[1] + 0.05) + 0.06;
    const [ux, uy] = this.queueWay(h, state);
    const shift = (length - item[1] - 0.1) / 2;
    const k = new Kit().at(ux * shift, uy * shift, 0, Math.atan2(uy, ux));
    for (const side of [-1, 1]) {
      k.box(0, side * (item[0] / 2 + 0.02), top - 0.1, length, 0.03, 0.09, C.steelDark, 0.006);
      for (const e of [-1, 1]) k.box(e * (length / 2 - 0.05), side * (item[0] / 2 + 0.02), 0, 0.045, 0.045, top - 0.08, C.steelDark, 0.006);
    }
    for (let x = -length / 2 + 0.05; x < length / 2; x += 0.09) k.rod(x, 0, top - 0.03, 0.028, item[0], "y", C.steel, 8);
    this.solid(k, into);
  }

  private tray(h: HandoverGuess, item: P3) {
    const top = h.drop[2] - item[2];
    const k = new Kit().at(h.drop[0], h.drop[1], 0, h.out);
    k.box(0, 0, top - 0.04, item[0] + 0.16, item[1] + 0.16, 0.04, C.wood, 0.01);
    k.box(0, 0, 0, 0.08, 0.08, top - 0.04, C.steelDark, 0.01).box(0, 0, 0, 0.42, 0.36, 0.03, C.steelDark, 0.01);
    this.solid(k);
  }

  private solid(k: Kit, into: Group = this) {
    const m = new Mesh(k.build(), this.stage.materials.matte);
    m.castShadow = m.receiveShadow = true;
    this.trash.push(m.geometry);
    into.add(m);
  }

  /** Reads when each arm grips, before a stretch of track is played. */
  load(track: Track) {
    this.hands.forEach((h, i) => {
      h.grips = gripTimes(track, i);
      h.before = takenBefore(track, h.grips, h.every);
      if (h.concept && h.hand && h.grips.length > 0) {
        // The tool is at the pick point when it grips, so that is where the goods wait.
        const at = sampleTrack(track, h.grips[0], emptyMoment(this.cast)).arms[i].q;
        const [x, y] = toolAt(h.concept.concept, at);
        const [s, c] = [Math.sin(h.base[2]), Math.cos(h.base[2])];
        h.stand.position.set(h.base[0] + c * x - s * y, h.base[1] + s * x + c * y, 0);
        h.label.at[0] = h.stand.position.x;
        h.label.at[1] = h.stand.position.y;
      }
    });
  }

  /** Takes the labels off the screen while another view is shown. */
  mute(on: boolean) {
    for (const r of this.rovers) {
      r.label.hidden = on;
      if (on) r.stop.hidden = true;
    }
    for (const h of this.hands) if (on) h.label.hidden = true;
  }

  /** Items that wait at all arms. */
  queued(): number {
    return this.hands.reduce((n, h) => n + Math.max(0, h.waiting), 0);
  }

  /** Robots stand where they wait when nothing is going on. */
  rest(lanes: Map<string, P2[]>) {
    this.rovers.forEach((r, i) => {
      const m = this.cast.mobiles[i];
      const lane = lanes.get(m.job_ids[0]);
      const at = m.waiting_place ?? lane?.[0] ?? [0, 0];
      const next = lane?.[0] ?? at;
      const yaw = Math.hypot(next[0] - at[0], next[1] - at[1]) > 0.1 ? Math.atan2(next[1] - at[1], next[0] - at[0]) : 0;
      this.putRover(r, at[0], at[1], yaw);
      r.field.visible = r.load.visible = false;
      r.stop.hidden = true;
      this.battery(r, -1);
    });
    for (const h of this.hands) {
      h.item.visible = false;
      h.label.hidden = true;
      if (h.queue) h.queue.count = h.hand ? 1 : 0;
      if (h.concept) h.concept.pose(h.concept.concept.joints.filter((j) => j.kind !== "fixed").map((j) => (j.kind === "prismatic" ? j.upper * 0.7 : j.lower > 0 ? 1.2 : -0.4)));
      if (h.arm && h.hand) this.point(h, [h.hand.pick[0], h.hand.pick[1], h.hand.pick[2] + 0.35], h.hand.out);
    }
    this.stacks.forEach((s) => s.fill(0));
    this.people.forEach((p) => (p.visible = false));
    this.ring.visible = false;
    this.stage.shadows();
  }

  /** Shows one instant of the shift. */
  apply(now: Moment) {
    let stopped = -1;
    now.mobiles.forEach((m, i) => {
      const r = this.rovers[i];
      this.putRover(r, m.x, m.y, m.yaw);
      r.load.visible = m.loaded;
      const stop = m.state === ROBOT_STATE.stoppedForPerson;
      if (stop) stopped = i;
      if (r.stop.hidden === stop) r.stop.hidden = !stop;
      const moving = m.state === ROBOT_STATE.driving && m.speed > 0.02;
      r.field.visible = stop || moving;
      if (r.field.visible) {
        const deep = stop ? 1.05 : watched(m.speed) + 0.12;
        r.field.material = stop ? this.floor.stop : this.floor.calm;
        r.field.scale.set(deep, 2 * r.half[1] + 0.2, 1);
        r.field.position.set(r.half[0] + deep / 2, 0, 0.022);
      }
      const icon = r.label.el.firstElementChild as HTMLElement;
      const charging = m.state === ROBOT_STATE.charging ? "1" : "0";
      if (icon.dataset.charging !== charging) icon.dataset.charging = charging;
      this.battery(r, Math.round(m.battery * 100));
    });

    let near = Infinity;
    this.ring.visible = false;
    now.people.forEach((p, i) => {
      const g = this.people[i];
      const w = this.walk[i];
      const step = Math.hypot(p.x - w.x, p.y - w.y);
      if (step > 0.002 && step < 1) w.yaw = Math.atan2(p.y - w.y, p.x - w.x);
      g.visible = true;
      const bob = step > 0.002 ? Math.abs(Math.sin(now.t * 7 + i)) * 0.03 : 0;
      g.position.set(p.x, p.y, bob);
      g.rotation.z = w.yaw;
      w.x = p.x;
      w.y = p.y;
      if (stopped < 0) return;
      const m = now.mobiles[stopped];
      const d = Math.hypot(p.x - m.x, p.y - m.y);
      if (d < near) {
        near = d;
        this.ring.visible = true;
        this.ring.position.set(p.x, p.y, 0.024);
      }
    });

    now.pallets.forEach((n, i) => this.stacks[i]?.fill(n));
    now.arms.forEach((a, i) => {
      const h = this.hands[i];
      if (!h) return;
      h.item.visible = a.holding;
      if (h.concept) h.concept.pose(a.q);
      else this.guess(h, now, a.holding);
      this.lineUp(h, now.t);
    });
    this.stage.shadows();
  }

  private putRover(r: Rover, x: number, y: number, yaw: number) {
    r.group.position.set(x, y, 0);
    r.group.rotation.z = yaw;
    r.label.at[0] = r.stop.at[0] = x;
    r.label.at[1] = r.stop.at[1] = y;
  }

  private battery(r: Rover, percent: number) {
    if (percent === r.shown) return;
    r.shown = percent;
    r.battery.textContent = percent < 0 ? r.name : `${percent}%`;
    const icon = r.label.el.firstElementChild as HTMLElement;
    icon.hidden = percent < 0;
    icon.style.setProperty("--level", String(percent / 100));
    r.label.el.classList.toggle("low", percent >= 0 && percent < 25);
    this.stage.labels.resized(r.label);
  }

  /** Items that wait: those that have come, less those that were taken. */
  private lineUp(h: Hand, t: number) {
    if (!h.queue) return;
    const came = arrivedBy(t, h.every);
    let taken = h.before;
    for (let i = 0; i < h.grips.length; i += 2) if (h.grips[i] <= t) taken++;
    const n = Math.max(0, came - taken);
    if (n === h.waiting) return;
    h.waiting = n;
    h.queue.count = Math.min(n, QUEUE);
    h.label.hidden = n <= QUEUE;
    h.label.el.textContent = `${n} waiting`;
    this.stage.labels.resized(h.label);
  }

  /** Moves a bought arm between the points where the simulator says the item is. */
  private guess(h: Hand, now: Moment, holding: boolean) {
    if (!h.hand || !h.arm) return;
    const g = h.grips;
    let i = 0;
    while (i < g.length && g[i] <= now.t) i++;
    const slotNow = h.pallet >= 0 ? (now.pallets[h.pallet] ?? 0) : 0;
    const slot = (n: number): [number, number, number, number] =>
      h.slots.length ? h.slots[Math.min(Math.max(n, 0), h.slots.length - 1)] : [h.hand!.drop[0], h.hand!.drop[1], h.hand!.drop[2], h.hand!.out];
    const pick = h.hand.pick;
    // A machine is emptied onto the tray and filled from it, turn by turn.
    const swap = h.pallet < 0 && Math.floor((i - (holding ? 1 : 0)) / 2) % 2 === 1;
    const from: [number, number, number, number] = [pick[0], pick[1], pick[2], h.hand.out];
    const to = slot(holding ? slotNow : slotNow - 1);
    const [a, b] = swap ? [to, from] : [from, to];
    let k: number;
    if (holding) {
      const [t0, t1] = [g[i - 1] ?? now.t - 1, g[i] ?? now.t + 2];
      k = smooth((now.t - t0) / Math.max(0.5, t1 - t0));
    } else {
      const [t0, t1] = [g[i - 1] ?? -9, g[i] ?? Infinity];
      // Back over the pick point in a second and a half, and wait there.
      k = 1 - smooth((now.t - t0) / Math.min(1.5, Math.max(0.4, t1 - t0)));
      if (k <= 0 && t1 - now.t > 0.7) {
        this.point(h, [a[0], a[1], a[2] + 0.22], a[3]);
        return;
      }
    }
    const high = Math.max(a[2], b[2]) + 0.12;
    const lift = Math.min(1, 4 * k, 4 * (1 - k));
    const z = (k < 0.5 ? a[2] : b[2]) * (1 - lift) + high * lift;
    const turn = Math.atan2(Math.sin(b[3] - a[3]), Math.cos(b[3] - a[3]));
    this.point(h, [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, z], a[3] + turn * k);
  }

  private point(h: Hand, p: P3, yaw: number) {
    const [s, c] = [Math.sin(h.base[2]), Math.cos(h.base[2])];
    const [dx, dy] = [p[0] - h.base[0], p[1] - h.base[1]];
    h.arm?.reach(c * dx + s * dy, c * dy - s * dx, p[2], yaw - h.base[2]);
  }

  /** Where a robot of this job is now, for the camera. */
  where(job: string): P3 | null {
    const i = this.cast.mobiles.findIndex((m) => m.job_ids.includes(job));
    if (i >= 0) return [this.rovers[i].group.position.x, this.rovers[i].group.position.y, 0.5];
    const h = this.hands.find((x) => x.job === job);
    return h ? [h.base[0], h.base[1], 1] : null;
  }

  dispose() {
    this.removeFromParent();
    for (const r of this.rovers) {
      this.stage.labels.remove(r.label);
      this.stage.labels.remove(r.stop);
    }
    for (const h of this.hands) this.stage.labels.remove(h.label);
    for (const t of this.trash) t.dispose();
  }
}

/** Where the grip face of a made-to-measure arm is, in the frame of its base. */
function toolAt(concept: RobotConcept, q: readonly number[]): P3 {
  const last = concept.links[concept.links.length - 1];
  return linkPoses(concept, q).get(last.name)?.xyz ?? [0, 0, 0];
}
