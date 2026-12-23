import {
  Box3,
  Color,
  DirectionalLight,
  Fog,
  Group,
  HemisphereLight,
  type Mesh,
  type MeshStandardMaterial,
  type Object3D,
  PCFShadowMap,
  PerspectiveCamera,
  PMREMGenerator,
  Raycaster,
  Scene,
  Vector2,
  Vector3,
  WebGLRenderer,
} from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import { RoomEnvironment } from "three/examples/jsm/environments/RoomEnvironment.js";
import { Labels } from "./labels";
import { Materials } from "./materials";

export interface Insets {
  top: number;
  right: number;
  bottom: number;
  left: number;
}

export interface View {
  /** What to look at, in the engine's coordinates. */
  min: [number, number, number];
  max: [number, number, number];
  /** Degrees round the model, 0 = from the south side, and down from straight above. */
  from?: number;
  down?: number;
  /** Free room round it, 1 = none. */
  room?: number;
}

/** A frame of an animation. Return `false` when it is over. */
export type Tick = (dt: number, now: number) => boolean | void;

const ease = (k: number) => (k < 0.5 ? 4 * k * k * k : 1 - Math.pow(-2 * k + 2, 3) / 2);

export const calm = () =>
  typeof matchMedia !== "undefined" && matchMedia("(prefers-reduced-motion: reduce)").matches;

/**
 * Renderer, camera and light. Draws only when something changed. `root` holds
 * things in the engine's coordinates (metres, z up).
 */
export class Stage {
  readonly renderer: WebGLRenderer;
  readonly scene = new Scene();
  readonly root = new Group();
  readonly camera = new PerspectiveCamera(32, 1, 0.05, 600);
  readonly controls: OrbitControls;
  readonly labels: Labels;
  readonly materials = new Materials();
  readonly sun = new DirectionalLight("#fff7ea", 2.35);
  /** Draw calls, triangles and milliseconds of the last frame, for tests. */
  readonly stats = { frames: 0, calls: 0, triangles: 0, ms: 0 };
  lost = false;
  /** The owner has turned the model by hand. */
  held = false;
  onLost?: (lost: boolean) => void;

  private dirty = true;
  private ticks = new Set<Tick>();
  private raf = 0;
  private last = 0;
  private flight: Tick | null = null;
  /** Start and goal of the flight. */
  private ends: Vector3[] = [];
  private size = new Vector2(1, 1);
  private insets: Insets = { top: 0, right: 0, bottom: 0, left: 0 };
  private view: View | null = null;
  private readonly ray = new Raycaster();
  private readonly resize: ResizeObserver;

  constructor(private readonly host: HTMLElement, labelHost: HTMLElement) {
    this.renderer = new WebGLRenderer({ antialias: true, powerPreference: "high-performance" });
    const r = this.renderer;
    r.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
    r.shadowMap.enabled = true;
    r.shadowMap.type = PCFShadowMap;
    r.shadowMap.autoUpdate = false;
    r.localClippingEnabled = true;
    r.domElement.className = "tw-canvas";
    r.domElement.tabIndex = 0;
    host.append(r.domElement);

    this.root.rotation.x = -Math.PI / 2;
    this.scene.add(this.root);
    this.room();
    this.scene.add(new HemisphereLight("#eef7ff", "#7d9a8c", 0.5));
    this.sun.castShadow = true;
    this.sun.shadow.mapSize.setScalar(window.innerWidth < 700 ? 1536 : 2560);
    this.sun.shadow.radius = 3.5;
    this.sun.shadow.bias = -0.0004;
    this.sun.shadow.normalBias = 0.025;
    this.scene.add(this.sun, this.sun.target);

    this.labels = new Labels(labelHost, this);
    const c = (this.controls = new OrbitControls(this.camera, r.domElement));
    c.enableDamping = !calm();
    c.dampingFactor = 0.12;
    c.maxPolarAngle = 1.32;
    c.minPolarAngle = 0.02;
    c.zoomToCursor = true;
    c.addEventListener("change", () => this.touch());
    c.addEventListener("start", () => {
      this.flight = null;
      this.held = true;
    });
    r.domElement.addEventListener("keydown", this.keys);
    r.domElement.addEventListener("webglcontextlost", (e) => {
      e.preventDefault();
      this.lost = true;
      this.onLost?.(true);
    });
    r.domElement.addEventListener("webglcontextrestored", () => {
      this.lost = false;
      this.room();
      this.shadows();
      this.onLost?.(false);
    });

    this.resize = new ResizeObserver(() => this.fitCanvas());
    this.resize.observe(host);
    this.fitCanvas();
    this.raf = requestAnimationFrame(this.frame);
  }

  /** Light from all sides, as in a bright room. It has to be made again when the graphics card forgot it. */
  private room() {
    const env = new PMREMGenerator(this.renderer);
    const light = env.fromScene(new RoomEnvironment(), 0.03).texture;
    env.dispose();
    const old = this.materials.matte.envMap;
    this.materials.light(light);
    this.scene.traverse((o) => {
      const m = (o as Mesh).material as MeshStandardMaterial | undefined;
      if (m?.envMap && m.envMap === old) m.envMap = light;
    });
  }

  /** Colour behind everything, and the haze it fades into. */
  ground(color: string, near: number, far: number) {
    this.scene.background = new Color(color);
    this.scene.fog = new Fog(color, near, far);
    this.touch();
  }

  /** Asks for one more picture. */
  touch() {
    this.dirty = true;
  }

  /** Something that throws a shadow has moved. */
  shadows() {
    this.renderer.shadowMap.needsUpdate = true;
    this.dirty = true;
  }

  animate(tick: Tick): () => void {
    this.ticks.add(tick);
    return () => this.ticks.delete(tick);
  }

  /** Runs `step` with 0..1 over `seconds`, at once when motion is not wanted. */
  tween(seconds: number, step: (k: number) => void, done?: () => void): () => void {
    let at = 0;
    const length = calm() ? 0 : seconds;
    return this.animate((dt) => {
      at += dt;
      const k = length === 0 ? 1 : Math.min(at / length, 1);
      step(ease(k));
      this.touch();
      if (k < 1) return true;
      done?.();
      return false;
    });
  }

  /** Part of the canvas that panels cover. The model is centred in the rest. */
  setInsets(insets: Insets) {
    const same = (Object.keys(insets) as (keyof Insets)[]).every((k) => Math.abs(insets[k] - this.insets[k]) < 1);
    if (same) return;
    this.insets = insets;
    this.offset();
    if (this.view) this.look(this.view);
  }

  /** Lights a floor of this size, with the light from the upper left. */
  light(min: [number, number], max: [number, number], height: number) {
    const mid = this.world([(min[0] + max[0]) / 2, (min[1] + max[1]) / 2, 0]);
    const reach = Math.hypot(max[0] - min[0], max[1] - min[1]) / 2 + height;
    this.sun.target.position.copy(mid);
    this.sun.position.copy(mid).add(new Vector3(-0.55, 1.15, 0.42).multiplyScalar(reach * 1.6));
    const cam = this.sun.shadow.camera;
    cam.left = cam.bottom = -reach;
    cam.right = cam.top = reach;
    cam.near = 0.1;
    cam.far = reach * 4;
    cam.updateProjectionMatrix();
    // One shadow pixel on the floor, so that flat surfaces don't shade themselves.
    const pixel = (2 * reach) / this.sun.shadow.mapSize.x;
    this.sun.shadow.normalBias = pixel * 1.6;
    this.sun.shadow.bias = -0.0002 - pixel * 0.004;
    this.shadows();
  }

  world(p: readonly number[]): Vector3 {
    return new Vector3(p[0], p[2] ?? 0, -p[1]);
  }

  /** Moves the camera so that the box fills the free part of the canvas. */
  look(view: View, seconds = 1.1) {
    this.view = view;
    const [a, b] = [this.world(view.min), this.world(view.max)];
    const box = new Box3().setFromPoints([a, b]);
    const target = box.getCenter(new Vector3());
    const down = ((view.down ?? 48) * Math.PI) / 180;
    const from = ((view.from ?? 18) * Math.PI) / 180;
    const back = new Vector3(Math.sin(down) * Math.sin(from), Math.cos(down), Math.sin(down) * Math.cos(from));
    const right = new Vector3(Math.cos(from), 0, -Math.sin(from));
    const up = new Vector3().crossVectors(back, right);
    const free = this.free();
    const tan = Math.tan((this.camera.fov * Math.PI) / 360);
    const tanH = (tan * free.h) / this.size.y;
    const tanW = (tan * free.w) / this.size.y;
    let distance = 0.4;
    const corner = new Vector3();
    for (let i = 0; i < 8; i++) {
      corner.set(i & 1 ? box.max.x : box.min.x, i & 2 ? box.max.y : box.min.y, i & 4 ? box.max.z : box.min.z).sub(target);
      const near = corner.dot(back);
      distance = Math.max(
        distance,
        Math.abs(corner.dot(right)) / tanW + near,
        Math.abs(corner.dot(up)) / tanH + near,
      );
    }
    this.fly(target, distance * (view.room ?? 1.12), down, from, seconds);
  }

  private fly(target: Vector3, distance: number, down: number, from: number, seconds: number) {
    const c = this.controls;
    c.minDistance = Math.min(0.6, distance / 2);
    c.maxDistance = Math.max(distance * 3.2, 30);
    const start = { target: c.target.clone(), d: this.camera.position.distanceTo(c.target), down: c.getPolarAngle(), from: c.getAzimuthalAngle() };
    let turn = (from - start.from) % (2 * Math.PI);
    if (turn > Math.PI) turn -= 2 * Math.PI;
    if (turn < -Math.PI) turn += 2 * Math.PI;
    const place = (k: number) => {
      c.target.lerpVectors(start.target, target, k);
      const [d, p, a] = [start.d + (distance - start.d) * k, start.down + (down - start.down) * k, start.from + turn * k];
      this.camera.position.set(Math.sin(p) * Math.sin(a), Math.cos(p), Math.sin(p) * Math.cos(a)).multiplyScalar(d).add(c.target);
      this.camera.lookAt(c.target);
      this.touch();
    };
    this.flight = null;
    this.ends = [start.target, target];
    if (seconds <= 0 || calm()) {
      place(1);
      c.update();
      return;
    }
    let at = 0;
    this.flight = (dt) => {
      at += dt;
      const k = Math.min(at / seconds, 1);
      place(ease(k));
      return k < 1;
    };
  }

  /** Carries the camera along by so many metres, also in the middle of a flight. */
  carry(dx: number, dy: number) {
    for (const v of [this.controls.target, this.camera.position, ...(this.flight ? this.ends : [])]) {
      v.x += dx;
      v.z -= dy;
    }
    this.touch();
  }

  /** A small picture of one thing, taken with the same light. */
  picture(thing: Object3D, ground: string, w = 480, h = 320): string {
    const set = new Scene();
    set.background = new Color(ground);
    const turned = new Group();
    turned.rotation.x = -Math.PI / 2;
    turned.add(thing);
    set.add(turned, new HemisphereLight("#ffffff", "#8fb0a2", 0.9));
    const box = new Box3().setFromObject(turned);
    const [mid, reach] = [box.getCenter(new Vector3()), box.getSize(new Vector3()).length() / 2];
    const light = new DirectionalLight("#fff7ea", 2.2);
    light.position.copy(mid).add(new Vector3(-0.4, 1.2, 0.9).multiplyScalar(reach * 3));
    light.target.position.copy(mid);
    set.add(light, light.target);
    const cam = new PerspectiveCamera(26, w / h, 0.01, 100);
    cam.position.copy(mid).add(new Vector3(0.72, 0.5, 0.95).normalize().multiplyScalar((reach * 1.02) / Math.tan((13 * Math.PI) / 180)));
    cam.lookAt(mid);
    const canvas = document.createElement("canvas");
    canvas.width = w;
    canvas.height = h;
    this.shoot(set, cam, w, h, (from) => canvas.getContext("2d")?.drawImage(from, 0, 0));
    turned.remove(thing);
    return canvas.toDataURL("image/jpeg", 0.86);
  }

  /** Draws another scene once at a size of its own, hands it over, and puts the view back. */
  shoot(scene: Scene, camera: PerspectiveCamera, w: number, h: number, take: (from: HTMLCanvasElement) => void) {
    const r = this.renderer;
    const ratio = r.getPixelRatio();
    r.setPixelRatio(1);
    r.setSize(w, h, false);
    r.shadowMap.needsUpdate = true;
    r.render(scene, camera);
    take(r.domElement);
    r.setPixelRatio(ratio);
    r.setSize(this.size.x, this.size.y);
    r.shadowMap.needsUpdate = true;
    r.render(this.scene, this.camera);
  }

  /** What lies under a point of the canvas. */
  hit(clientX: number, clientY: number, among: Object3D[]) {
    const r = this.renderer.domElement.getBoundingClientRect();
    const at = new Vector2(((clientX - r.left) / r.width) * 2 - 1, 1 - ((clientY - r.top) / r.height) * 2);
    this.ray.setFromCamera(at, this.camera);
    return this.ray.intersectObjects(among, false)[0] ?? null;
  }

  get width() {
    return this.size.x;
  }
  get height() {
    return this.size.y;
  }

  free() {
    const { top, right, bottom, left } = this.insets;
    const w = Math.max(80, this.size.x - left - right);
    const h = Math.max(80, this.size.y - top - bottom);
    return { x: left, y: top, w, h };
  }

  dispose() {
    cancelAnimationFrame(this.raf);
    this.resize.disconnect();
    this.controls.dispose();
    this.labels.dispose();
    this.materials.dispose();
    this.renderer.dispose();
    this.renderer.domElement.remove();
  }

  private fitCanvas() {
    const { clientWidth: w, clientHeight: h } = this.host;
    if (w === 0 || h === 0) return;
    this.size.set(w, h);
    this.renderer.setSize(w, h);
    this.camera.aspect = w / h;
    this.offset();
    if (this.view) this.look(this.view, 0);
    this.touch();
  }

  private offset() {
    const f = this.free();
    const [w, h] = [this.size.x, this.size.y];
    this.camera.setViewOffset(w, h, w / 2 - (f.x + f.w / 2), h / 2 - (f.y + f.h / 2), w, h);
    this.camera.updateProjectionMatrix();
    this.touch();
  }

  private readonly keys = (e: KeyboardEvent) => {
    const c = this.controls;
    const by = 0.16;
    const moves: Record<string, () => void> = {
      ArrowLeft: () => this.orbit(-by, 0),
      ArrowRight: () => this.orbit(by, 0),
      ArrowUp: () => this.orbit(0, -by),
      ArrowDown: () => this.orbit(0, by),
      "+": () => this.zoom(0.85),
      "=": () => this.zoom(0.85),
      "-": () => this.zoom(1.18),
    };
    const move = moves[e.key];
    if (!move) return;
    e.preventDefault();
    this.flight = null;
    move();
    c.update();
    this.touch();
  };

  orbit(round: number, down: number) {
    const c = this.controls;
    const d = this.camera.position.distanceTo(c.target);
    const p = Math.min(c.maxPolarAngle, Math.max(c.minPolarAngle, c.getPolarAngle() + down));
    const a = c.getAzimuthalAngle() + round;
    this.camera.position.set(Math.sin(p) * Math.sin(a), Math.cos(p), Math.sin(p) * Math.cos(a)).multiplyScalar(d).add(c.target);
    this.camera.lookAt(c.target);
  }

  private zoom(by: number) {
    this.camera.position.sub(this.controls.target).multiplyScalar(by).add(this.controls.target);
  }

  private readonly frame = (now: number) => {
    this.raf = requestAnimationFrame(this.frame);
    const dt = Math.min((now - this.last) / 1000, 0.1);
    this.last = now;
    if (this.lost) return;
    const begin = performance.now();
    if (this.flight && this.flight(dt, now) === false) this.flight = null;
    for (const tick of this.ticks) {
      if (tick(dt, now) === false) this.ticks.delete(tick);
    }
    if (!this.flight) this.controls.update(dt);
    if (!this.dirty) return;
    this.dirty = false;
    // Depth is only exact enough when the near plane goes with the distance.
    const far = this.camera.position.distanceTo(this.controls.target);
    if (Math.abs(far * 0.02 - this.camera.near) > this.camera.near * 0.15) {
      this.camera.near = Math.max(0.01, far * 0.02);
      this.camera.far = Math.max(60, far * 16);
      this.camera.updateProjectionMatrix();
    }
    this.renderer.render(this.scene, this.camera);
    this.labels.place();
    this.stats.frames++;
    this.stats.calls = this.renderer.info.render.calls;
    this.stats.triangles = this.renderer.info.render.triangles;
    this.stats.ms = performance.now() - begin;
  };
}
