import { Group, Mesh, MeshBasicMaterial, type Object3D, Plane, Vector3 } from "three";
import { firstPicture } from "../demos";
import { rounded, squeeze } from "../floor";
import { metres } from "../format";
import type { Moment, Track } from "../track";
import type { Cast, LayoutView, Measurement, P2, P3, Station, TwinState } from "../types";
import { ArmModel, mobileShape } from "./bodies";
import { Cloud } from "./cloud";
import { Crew } from "./crew";
import { corners, drawWalls, Slab, wallHeight, wallsKnown } from "./hall";
import { Kit } from "./kit";
import type { Label } from "./labels";
import { chargerModel, FloorPaint, laneMesh } from "./lanes";
import { drawStation, newKits } from "./machines";
import { clipped, type Materials } from "./materials";
import { Mat } from "./mat";
import { PAINT as C } from "./palette";
import { calm, type Stage, type View } from "./stage";
import { Tape } from "./tape";

/** The solid model of one layout. */
interface Model {
  group: Group;
  slab: Slab;
  meshes: Mesh[];
  proxies: Mesh[];
}

export type Picked = { kind: "station"; id: string };

const span = (l: LayoutView) => Math.max(l.bounds.max[0] - l.bounds.min[0], l.bounds.max[1] - l.bounds.min[1]);

/** The factory on its mat, and all that is drawn on top of it. */
export class FactoryScene {
  readonly root = new Group();
  onPick?: (p: Picked) => void;
  onJob?: (job: string) => void;
  /** Set while robots run: a tap goes along with a robot instead of opening its job. */
  riding = false;
  private ride: { body: Object3D; x: number; y: number } | null = null;
  onGap?: (measurement: string) => void;

  private readonly mat = new Mat();
  private readonly floor = new FloorPaint();
  private readonly tapeModel: Tape;
  private readonly tapeLabel: Label;
  private model: Model | null = null;
  private layout: LayoutView | null = null;
  private tags: Label[] = [];
  private gapTags: Label[] = [];
  private frame: Mesh | null = null;
  private watchers: { group: Group; cone: MeshBasicMaterial; stop(): void } | null = null;
  private lanes: Group | null = null;
  private laneWays = new Map<string, P2[]>();
  private crew: Crew | null = null;
  private squeezes: Label[] = [];
  private stopRun: (() => void) | null = null;
  private stopTape: (() => void) | null = null;
  private stopGreeting: (() => void) | null = null;
  private down: { x: number; y: number; t: number } | null = null;
  private unsubscribe: (() => void)[] = [];

  constructor(private readonly stage: Stage) {
    stage.root.add(this.root);
    this.root.add(this.mat);
    this.tapeModel = new Tape(stage.materials.matte);
    this.root.add(this.tapeModel);
    const el = document.createElement("div");
    el.className = "tw-size";
    this.tapeLabel = stage.labels.add({ el, at: [0, 0, 0], rank: 90, keep: true, lift: 16, hidden: true });
    const canvas = stage.renderer.domElement;
    const press = (e: PointerEvent) => (this.down = { x: e.clientX, y: e.clientY, t: e.timeStamp });
    const lift = (e: PointerEvent) => {
      const d = this.down;
      this.down = null;
      if (!d || Math.hypot(e.clientX - d.x, e.clientY - d.y) > 8 || e.timeStamp - d.t > 600) return;
      this.tap(e.clientX, e.clientY);
    };
    canvas.addEventListener("pointerdown", press);
    canvas.addEventListener("pointerup", lift);
    this.unsubscribe.push(() => {
      canvas.removeEventListener("pointerdown", press);
      canvas.removeEventListener("pointerup", lift);
    });
  }

  theme(dark: boolean) {
    const [ground, line] = dark ? ["#0f3b30", "#6fb899"] : ["#1f6d57", "#bfeeda"];
    this.mat.paint(ground, line);
    const size = this.layout ? span(this.layout) : 20;
    this.mat.focus(size);
    this.stage.ground(dark ? "#0a2a22" : "#14503f", size * 4, size * 13);
  }

  /** View of the whole hall, turned so that it fills the free part of the screen. */
  home(seconds = 1.1) {
    this.ride = null;
    const l = this.layout;
    if (l) this.stage.look(this.homeView(l), seconds);
  }

  private homeView(l: LayoutView): View {
    const { min, max } = l.bounds;
    const free = this.stage.free();
    const wide = free.w > free.h * 1.05;
    return {
      min: [min[0] - 0.02 * span(l), min[1] - 0.05 * span(l), 0],
      max: [max[0], max[1], wallsKnown(l) ? wallHeight(l) : Math.max(0.3, ...l.stations.map((s) => s.height_m))],
      from: wide ? 20 : 28,
      down: wide ? 46 : 40,
      room: wide ? 1.04 : 0.98,
    };
  }

  /** The first picture: a factory at work, turning slowly, before anything is chosen. */
  greet() {
    this.clear();
    const l = firstPicture();
    this.layout = l;
    this.ground(l.bounds.max);
    this.model = this.build(l, this.stage.materials);
    const paint = this.stage.materials.matte;
    const ways: { kind: string; size: [number, number, number]; speed: number; way: P2[] }[] = [
      { kind: "amr", size: [0.8, 0.58, 0.3], speed: 1.1, way: [[4.4, 10.4], [9.2, 9.9], [14.4, 9.6], [14.6, 5.4], [9.4, 5.2], [4.6, 5.6], [4.4, 10.4]] },
      { kind: "autonomous_forklift", size: [2.84, 1.2, 2.15], speed: 0.8, way: [[16, 7.6], [21.8, 7.8], [22.4, 2.2], [15.2, 1.9], [15.4, 7.2], [16, 7.6]] },
    ];
    const g = new Group();
    const movers = ways.map((w) => {
      const m = new Mesh(mobileShape(w.kind, ...w.size).geometry, paint);
      m.castShadow = m.receiveShadow = true;
      g.add(m);
      const p = rounded(w.way, 1.6);
      const at = [0];
      for (let i = 1; i < p.length; i++) at.push(at[i - 1] + Math.hypot(p[i][0] - p[i - 1][0], p[i][1] - p[i - 1][1]));
      return { m, p, at, speed: w.speed };
    });
    this.root.add(g);
    const place = (t: number) => {
      for (const { m, p, at, speed } of movers) {
        const d = (t * speed + 3) % at[at.length - 1];
        let i = 1;
        while (at[i] < d) i++;
        const k = (d - at[i - 1]) / (at[i] - at[i - 1] || 1);
        m.position.set(p[i - 1][0] + (p[i][0] - p[i - 1][0]) * k, p[i - 1][1] + (p[i][1] - p[i - 1][1]) * k, 0);
        m.rotation.z = Math.atan2(p[i][1] - p[i - 1][1], p[i][0] - p[i - 1][0]);
      }
      this.stage.shadows();
    };
    place(0);
    this.home(0);
    let t = 0;
    const stop = this.stage.animate((dt) => {
      if (calm()) return false;
      t += dt;
      place(t);
      if (!this.stage.held) this.stage.orbit(dt * 0.035, 0);
      return true;
    });
    this.stopGreeting = () => {
      stop();
      g.removeFromParent();
      for (const { m } of movers) m.geometry.dispose();
      this.stopGreeting = null;
    };
  }

  /** An empty mat with cameras that look round, while the engine works. */
  waitFor(size: P2) {
    this.clear();
    const l = { bounds: { min: [0, 0], max: size } } as LayoutView;
    this.layout = l;
    this.ground(size);
    this.watch(size);
    this.stage.look(this.homeView(l), 0.9);
  }

  private ground(size: P2, at: P2 = [0, 0]) {
    const big = Math.max(...size) > 30;
    this.mat.rule(size[0], size[1], big);
    this.mat.focus(Math.max(...size), [size[0] / 2, size[1] / 2]);
    this.mat.position.set(at[0], at[1], 0);
    this.stage.light(at, [at[0] + size[0], at[1] + size[1]], Math.max(...size) * 0.12);
    this.stage.controls.maxDistance = Math.max(...size) * 5;
    this.stage.touch();
  }

  /** Cameras on poles in the corners, each with a cone of view that sweeps the floor. */
  private watch(size: P2) {
    this.unwatch();
    const g = new Group();
    const s = Math.max(...size);
    const tall = s * 0.13;
    const cone = new MeshBasicMaterial({ color: "#d8fff0", transparent: true, opacity: 0.13, depthWrite: false, side: 2, toneMapped: false });
    const heads: Group[] = [];
    const [w, d] = size;
    const places: [number, number, number][] = [[0, 0, Math.PI / 4], [w, 0, (3 * Math.PI) / 4], [w, d, (-3 * Math.PI) / 4], [0, d, -Math.PI / 4]];
    const u = s * 0.02;
    const pole = new Kit().cyl(0, 0, 0, u * 0.14, tall, C.steelDark, 10).build();
    const head = new Kit().box(0, 0, -u * 0.4, u * 1.8, u * 0.85, u * 0.85, C.white, u * 0.12).rod(u * 0.95, 0, 0, u * 0.33, u * 0.35, "x", C.ink, 18).build();
    const reach = s * 0.52;
    const beam = new Kit().face([[0, 0, 0], [reach, -reach * 0.52, -tall], [reach, reach * 0.52, -tall]], [0, 0, 1], C.white).build();
    for (const [x, y, yaw] of places) {
      const stand = new Mesh(pole, this.stage.materials.matte);
      stand.castShadow = true;
      stand.position.set(x, y, 0);
      const h = new Group();
      const eye = new Mesh(head, this.stage.materials.matte);
      eye.castShadow = true;
      h.add(eye, new Mesh(beam, cone));
      h.position.set(x, y, tall);
      h.rotation.z = h.userData.yaw = yaw;
      heads.push(h);
      g.add(stand, h);
    }
    this.root.add(g);
    let t = 0;
    const stop = this.stage.animate((dt) => {
      if (calm()) return false;
      t += dt;
      heads.forEach((h, i) => (h.rotation.z = (h.userData.yaw as number) + Math.sin(t * 1.5 + i * 1.3) * 0.62));
      this.stage.shadows();
      return true;
    });
    this.watchers = {
      group: g,
      cone,
      stop: () => {
        stop();
        g.removeFromParent();
        for (const x of [pole, head, beam]) x.dispose();
        cone.dispose();
      },
    };
    this.stage.shadows();
  }

  private unwatch() {
    this.watchers?.stop();
    this.watchers = null;
  }

  /**
   * Shows a site. With `cloud` the points of the scan sweep in first and the machines
   * grow out of them. A site shown before is followed by a change of size.
   */
  show(state: TwinState, how: { cloud?: P3[]; from?: LayoutView; instant?: boolean; stay?: boolean } = {}): Promise<void> {
    const before = how.from ?? null;
    this.stopGreeting?.();
    this.stopTape?.();
    this.hideRobots();
    const l = state.layout;
    this.layout = l;
    this.dropModel();
    const { min, max } = l.bounds;
    const size: P2 = [max[0] - min[0], max[1] - min[1]];
    if (!before) this.ground(size, min);

    if (how.instant || calm() || (!how.cloud && !before)) {
      this.unwatch();
      this.model = this.build(l, this.stage.materials);
      this.name(l);
      if (!how.stay) this.home(how.instant ? 0 : 1);
      return Promise.resolve();
    }
    if (before) return this.shrink(l, before);
    return this.condense(l, size, how.cloud ?? []);
  }

  /**
   * The whole model glides from its old size to the new one, against the lines of the mat.
   * The camera keeps still meanwhile, or nobody would see it.
   */
  private shrink(l: LayoutView, before: LayoutView): Promise<void> {
    this.model = this.build(l, this.stage.materials);
    const g = this.model.group;
    const k0 = (before.bounds.max[0] - before.bounds.min[0]) / (l.bounds.max[0] - l.bounds.min[0]);
    if (Math.abs(k0 - 1) < 0.004) {
      this.name(l);
      return Promise.resolve();
    }
    const { min } = l.bounds;
    const size = (k: number) => {
      g.scale.setScalar(k);
      g.position.set(min[0] * (1 - k), min[1] * (1 - k), 0);
      this.stage.shadows();
    };
    size(k0);
    return new Promise((done) =>
      this.stage.tween(1.7, (k) => size(k0 + (1 - k0) * k), () => {
        size(1);
        this.name(l);
        done();
      }),
    );
  }

  private condense(l: LayoutView, size: P2, cloud: P3[]): Promise<void> {
    if (!this.watchers) this.watch(size);
    this.home(1);
    const top = Math.max(...l.stations.map((s) => s.height_m), wallHeight(l)) + 0.15;
    const cut = new Plane(new Vector3(0, -1, 0), -0.06);
    const cutting = clipped(this.stage.materials, cut);
    const model = (this.model = this.build(l, cutting));
    model.slab.fade(0);
    const points = new Cloud(cloud, l.bounds, Math.max(top, l.ceiling_m ?? 0), this.stage.renderer.getPixelRatio());
    this.root.add(points.points);
    return new Promise((done) => {
      this.stage.tween(2.6, (k) => points.show(k), () => {
        points.show(1);
        this.stage.tween(
          1.9,
          (k) => {
            const z = -0.05 + (top + 0.1) * k;
            cut.constant = z;
            points.solid(z);
            model.slab.fade(Math.min(1, k * 5));
            if (this.watchers) this.watchers.cone.opacity = 0.13 * (1 - k);
            this.stage.shadows();
          },
          () => {
            points.dispose();
            this.unwatch();
            // Back to the plain materials: cutting costs time on every pixel.
            const plain = this.stage.materials.all();
            cutting.all().forEach((m, i) => {
              for (const mesh of model.meshes) if (mesh.material === m) mesh.material = plain[i];
            });
            cutting.dispose();
            model.slab.fade(1);
            this.name(l);
            this.stage.shadows();
            done();
          },
        );
      });
    });
  }

  private build(l: LayoutView, paint: Materials): Model {
    const group = new Group();
    const slab = new Slab(l, this.stage.materials.matte.envMap);
    group.add(slab.base, slab.mesh);
    const kits = newKits();
    drawWalls(kits, l);
    for (const s of l.stations) drawStation(kits, s);
    const meshes: Mesh[] = [];
    for (const [kit, m] of [[kits.matte, paint.matte], [kits.metal, paint.metal], [kits.glass, paint.glass]] as const) {
      if (kit.empty) continue;
      const mesh = new Mesh(kit.build(), m);
      mesh.castShadow = m !== paint.glass;
      mesh.receiveShadow = m !== paint.glass;
      if (m === paint.glass) mesh.renderOrder = 4;
      meshes.push(mesh);
      group.add(mesh);
    }
    const proxies = l.stations.map((s) => {
      const k = new Kit().at(s.footprint.center[0], s.footprint.center[1], 0, s.footprint.yaw);
      const m = new Mesh(k.box(0, 0, 0, 2 * s.footprint.half[0], 2 * s.footprint.half[1], Math.max(0.1, s.height_m), C.ink, 0).build(), this.stage.materials.matte);
      m.visible = false;
      m.userData.id = s.id;
      group.add(m);
      return m;
    });
    this.root.add(group);
    this.stage.shadows();
    return { group, slab, meshes, proxies };
  }

  /** Name plates of machines and doors. */
  private name(l: LayoutView) {
    this.dropTags();
    const area = (s: Station) => s.footprint.half[0] * s.footprint.half[1];
    const most = Math.max(...l.stations.map(area), 1e-6);
    for (const s of l.stations) {
      const el = document.createElement("button");
      el.type = "button";
      el.className = "tw-tag";
      el.textContent = s.label;
      el.addEventListener("click", () => this.onPick?.({ kind: "station", id: s.id }));
      this.tags.push(
        this.stage.labels.add({ el, at: [...s.footprint.center, s.height_m], rank: 20 + (10 * area(s)) / most + (s.stage ? 5 : 0), lift: 6 }),
      );
    }
    for (const d of l.doors) {
      const el = document.createElement("div");
      el.className = d.is_exit ? "tw-door exit" : "tw-door";
      el.textContent = d.is_exit ? "Exit" : "Door";
      this.tags.push(
        this.stage.labels.add({ el, at: [(d.a[0] + d.b[0]) / 2, (d.a[1] + d.b[1]) / 2, wallHeight(l) * 0.6], rank: 8, lift: 2 }),
      );
    }
  }

  /** Small yellow tags on the gaps that are worth a look. */
  gaps(list: Measurement[]) {
    for (const t of this.gapTags) this.stage.labels.remove(t);
    this.gapTags = list.map((m, i) => {
      const el = document.createElement("button");
      el.type = "button";
      el.className = "tw-gap";
      el.textContent = metres(m.value_m);
      el.setAttribute("aria-label", `${m.label}, ${metres(m.value_m)}`);
      el.addEventListener("click", () => this.onGap?.(m.id));
      const at = m.line[0].map((v, k) => (v + m.line[1][k]) / 2) as P3;
      return this.stage.labels.add({ el, at, rank: 40 - i, lift: 4 });
    });
    this.stage.touch();
  }

  /** Pulls a tape along one size and goes there, or puts it away. */
  tape(m: Measurement | null, fly = true) {
    this.stopTape?.();
    this.stopTape = null;
    if (!m || !this.layout) {
      this.tapeModel.visible = false;
      this.tapeLabel.hidden = true;
      this.stage.touch();
      return;
    }
    const s = span(this.layout);
    const line = this.moveOut(m);
    this.tapeModel.set(line, s);
    this.tapeLabel.el.textContent = metres(m.value_m);
    this.stage.labels.resized(this.tapeLabel);
    this.tapeLabel.at = this.tapeModel.middle();
    this.tapeLabel.hidden = true;
    this.tapeModel.pull(0.001);
    this.stopTape = this.stage.tween(0.9, (k) => this.tapeModel.pull(Math.max(k, 0.001)), () => {
      this.tapeLabel.hidden = false;
      this.stage.shadows();
    });
    if (!fly) return;
    if (m.subject === "room" && m.kind !== "ceiling_height") {
      this.home();
      return;
    }
    const lo = line[0].map((v, i) => Math.min(v, line[1][i])) as P3;
    const hi = line[0].map((v, i) => Math.max(v, line[1][i])) as P3;
    const pad = Math.max(1.1, Math.hypot(hi[0] - lo[0], hi[1] - lo[1]) * 0.6, s * 0.045);
    const tall = m.kind === "station_height" || m.kind === "ceiling_height";
    this.stage.look({
      min: [lo[0] - pad, lo[1] - pad, 0],
      max: [hi[0] + pad, hi[1] + pad, Math.max(hi[2], 0.6)],
      from: 24,
      down: tall ? 62 : 38,
    });
  }

  /** The length of the hall is taped outside the wall, where nothing is in the way. */
  private moveOut(m: Measurement): [P3, P3] {
    if (m.kind !== "room_length" && m.kind !== "room_width") return m.line;
    const off = span(this.layout!) * 0.018 + 0.16;
    return m.line.map((p) => (m.kind === "room_length" ? [p[0], p[1] - off, 0] : [p[0] - off, p[1], 0])) as [P3, P3];
  }

  /** Puts a yellow frame round one machine. */
  select(id: string | null, fly = false) {
    this.frame?.removeFromParent();
    this.frame?.geometry.dispose();
    this.frame = null;
    const s = this.layout?.stations?.find((x) => x.id === id);
    for (const t of this.tags) t.el.classList.toggle("on", !!s && t.el.textContent === s.label);
    if (s) {
      const k = new Kit();
      const t = Math.max(0.05, span(this.layout!) * 0.004);
      const p = corners({ ...s.footprint, half: [s.footprint.half[0] + t, s.footprint.half[1] + t] });
      p.forEach((a, i) => k.beam([a[0], a[1], t / 2], [p[(i + 1) % 4][0], p[(i + 1) % 4][1], t / 2], t, t, C.tape));
      this.frame = new Mesh(k.build(), this.stage.materials.matte);
      this.root.add(this.frame);
      if (fly) {
        const pad = Math.max(1, s.footprint.half[0]);
        const c = s.footprint.center;
        const h = Math.max(...s.footprint.half);
        this.stage.look({ min: [c[0] - h - pad, c[1] - h - pad, 0], max: [c[0] + h + pad, c[1] + h + pad, s.height_m], from: 24, down: 52 });
      }
    }
    this.stage.touch();
  }

  /** Ways, chargers and robots of the proposal. */
  showRobots(state: TwinState, cast: Cast) {
    this.hideRobots();
    const p = state.proposal;
    if (!p) return;
    const g = (this.lanes = new Group());
    this.laneWays.clear();
    p.assignments.forEach((a, i) => {
      if (!a.route || a.units === 0) return;
      const own = a.candidates.find((c) => c.robot_id === a.chosen);
      const need = own?.checks.find((c) => c.name === "Aisle width")?.need ?? (a.concept ? a.concept.envelope_m[1] + 1 : 1.5);
      const wide = Math.min(need, a.route.min_width_m);
      this.laneWays.set(a.job_id, a.route.points);
      const lane = laneMesh(a.route.points, wide, Math.min(0.42, wide * 0.3), this.floor, 0.008 + i * 0.0012);
      lane.userData.job = a.job_id;
      g.add(lane);
    });
    for (const c of p.chargers) {
      const m = cast.mobiles.find((x) => c.serves.includes(x.robot_id));
      g.add(chargerModel(c, m?.size_m ?? [0.9, 0.6], this.floor, this.stage.materials.matte));
    }
    this.root.add(g);
    this.crew = new Crew(this.stage, this.floor, cast, state, (job, body, tall) => this.pick(job, body, tall));
    this.root.add(this.crew);
    this.crew.rest(this.laneWays);
    if (!calm()) {
      this.stopRun = this.stage.animate((dt) => {
        this.floor.run(dt);
        this.stage.touch();
        return true;
      });
    }
    this.stage.shadows();
  }

  hideRobots() {
    this.ride = null;
    this.stopRun?.();
    this.stopRun = null;
    this.focusJob(null);
    this.crew?.dispose();
    this.crew = null;
    this.lanes?.traverse((o) => {
      (o as Mesh).geometry?.dispose();
      (o.userData.dispose as (() => void) | undefined)?.();
    });
    this.lanes?.removeFromParent();
    this.lanes = null;
    this.stage.shadows();
  }

  /** Shows the way of one job alone, with its narrowest place taped. */
  focusJob(job: string | null, state?: TwinState, fly = true) {
    for (const s of this.squeezes) this.stage.labels.remove(s);
    this.squeezes = [];
    for (const m of this.lanes?.children ?? []) if (m.userData.job) m.visible = !job || m.userData.job === job;
    const a = state?.proposal?.assignments.find((x) => x.job_id === job);
    if (!job || !a || !this.layout) {
      if (!job) this.tape(null);
      return;
    }
    const tight = a.route ? squeeze(a.route, this.layout) : null;
    if (tight && a.route) {
      const [x, y] = tight.at;
      const [u, v] = [(tight.across[0] * tight.width_m) / 2, (tight.across[1] * tight.width_m) / 2];
      this.tape(
        { id: "squeeze", kind: "gap_width", subject: "", label: "", value_m: tight.width_m, sigma_m: 0, line: [[x - u, y - v, 0.03], [x + u, y + v, 0.03]], status: { state: "proposed" } },
        false,
      );
    } else this.tape(null);
    if (!fly) return;
    const pts: P2[] = a.route ? [...a.route.points] : [];
    const at = this.crew?.where(job);
    if (at) pts.push([at[0], at[1]]);
    if (pts.length === 0) return this.home();
    const pad = a.route ? 1.4 : 2.2;
    this.stage.look({
      min: [Math.min(...pts.map((p) => p[0])) - pad, Math.min(...pts.map((p) => p[1])) - pad, 0],
      max: [Math.max(...pts.map((p) => p[0])) + pad, Math.max(...pts.map((p) => p[1])) + pad, 1.6],
      from: 24,
      down: 46,
    });
  }

  /** Gets a stretch of the shift ready to play. */
  load(track: Track) {
    this.crew?.load(track);
  }

  queued(): number {
    return this.crew?.queued() ?? 0;
  }

  moment(now: Moment) {
    this.crew?.apply(now);
    const at = this.ride?.body.position;
    if (!this.ride || !at) return;
    this.stage.carry(at.x - this.ride.x, at.y - this.ride.y);
    this.ride.x = at.x;
    this.ride.y = at.y;
  }

  rest() {
    this.crew?.rest(this.laneWays);
  }

  /** Hides everything while another view is on the table. */
  wake(on: boolean) {
    this.root.visible = on;
    for (const t of [...this.tags, ...this.gapTags]) t.hidden = !on;
    this.crew?.mute(!on);
    if (!on) this.tapeLabel.hidden = true;
    this.stage.shadows();
  }

  relight() {
    const l = this.layout;
    if (l) this.stage.light(l.bounds.min, l.bounds.max, span(l) * 0.12);
  }

  /** A bought arm on its own, for a picture. */
  arm(reach: number): ArmModel {
    const arm = new ArmModel(reach, 0.45, this.stage.materials.matte);
    arm.reach(reach * 0.62, reach * 0.2, 0.75, 0);
    return arm;
  }

  /** Keeps the lanes quiet while robots drive on them. */
  quiet(on: boolean) {
    this.riding = on;
    // Now the robots matter more than the names of the machines.
    for (const t of this.tags) t.hidden = on;
    this.floor.arrow.opacity = on ? 0.35 : 1;
    for (const g of this.lanes?.children ?? []) if (g.userData.paint) (g.userData.paint as MeshBasicMaterial).opacity = on ? 0.45 : 1;
    this.stage.touch();
  }

  private pick(job: string, body: Object3D, tall: number) {
    if (!this.riding) return this.onJob?.(job);
    const { x, y } = body.position;
    this.ride = { body, x, y };
    const r = 1.9;
    this.stage.look({ min: [x - r, y - r, 0], max: [x + r, y + r, tall], from: 24, down: 58, room: 1.05 });
  }

  private tap(x: number, y: number) {
    const robots = this.crew?.targets ?? [];
    const hit = this.stage.hit(x, y, [...robots.map((t) => t.mesh), ...(this.model?.proxies ?? [])]);
    if (!hit) return;
    const robot = robots.find((t) => t.mesh === hit.object);
    if (robot) this.pick(robot.jobs[0], robot.body, robot.tall);
    else this.onPick?.({ kind: "station", id: hit.object.userData.id as string });
  }

  private dropTags() {
    for (const t of this.tags) this.stage.labels.remove(t);
    this.tags = [];
  }

  private dropModel() {
    this.select(null);
    this.dropTags();
    this.gaps([]);
    if (!this.model) return;
    this.model.group.removeFromParent();
    this.model.slab.dispose();
    for (const m of [...this.model.meshes, ...this.model.proxies]) m.geometry.dispose();
    this.model = null;
  }

  clear() {
    this.stopGreeting?.();
    this.stopTape?.();
    this.tape(null);
    this.hideRobots();
    this.dropModel();
    this.unwatch();
    this.layout = null;
  }

  dispose() {
    this.clear();
    for (const off of this.unsubscribe) off();
    this.tapeModel.dispose();
    this.stage.labels.remove(this.tapeLabel);
    this.floor.dispose();
    this.root.removeFromParent();
  }
}

