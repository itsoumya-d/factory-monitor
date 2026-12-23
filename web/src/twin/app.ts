import { createStore } from "zustand/vanilla";
import { changeProgram, type Round, type Writer, WriterError } from "./claude";
import type { Work } from "./brief";
import { DEMOS } from "./demos";
import { Cancelled, type Engine, EngineError, WasmEngine } from "./engine";
import { Player } from "./player";
import type { AuthorOutcome, Measurement, P3, Plan, PlayResult, Question, StartResult, TwinState } from "./types";

export type StepId = "scan" | "sizes" | "robots" | "run";
export const STEPS: StepId[] = ["scan", "sizes", "robots", "run"];

export interface Busy {
  /** Which job is running, for the words beside the bar. */
  what: "scan" | "sizes" | "robots" | "shift" | "photo" | "back";
  since: number;
  /** Seconds this usually takes. */
  about: number;
}

export interface Chat {
  job: string;
  running: boolean;
  /** Round in which Claude is writing now, 0 while nothing runs. */
  writing: number;
  rounds: Round[];
  before: Plan | null;
  trouble: string | null;
  done: boolean | null;
}

export interface AppState {
  step: StepId;
  site: TwinState | null;
  /** Points of the scan, only right after it. */
  cloud: P3[] | null;
  /** The scan is still being shown. */
  arriving: boolean;
  demo: string | null;
  /** `true` while the owner marks a photo of their own. */
  photo: boolean;
  /** The owner is telling what work is done in the hall. */
  work: boolean;
  /** What was told, to go on from. */
  works: { works: Work[]; rest: string } | null;
  /** True sizes that a pretend tape reads off the made-up photo, by measurement id. */
  tape: Record<string, number>;
  /** Hall size to show while waiting. */
  expect: [number, number] | null;
  busy: Busy | null;
  error: string | null;
  /** Questions the owner skipped. */
  skipped: string[];
  /** Size the owner is looking at. */
  size: string | null;
  /** Machine the owner tapped. */
  thing: string | null;
  /** Who stands where, before anything is played. */
  setup: PlayResult | null;
  job: string | null;
  studio: string | null;
  player: Player | null;
  chat: Chat | null;
}

const EMPTY: AppState = {
  step: "scan",
  site: null,
  cloud: null,
  arriving: false,
  demo: null,
  photo: false,
  work: false,
  works: null,
  tape: {},
  expect: null,
  busy: null,
  error: null,
  skipped: [],
  size: null,
  thing: null,
  setup: null,
  job: null,
  studio: null,
  player: null,
  chat: null,
};

const KEY = "factory-twin-1";

interface Saved {
  step: StepId;
  demo: string | null;
  skipped: string[];
  tape?: Record<string, number>;
  calls: { method: string; params: object }[];
}

/** localStorage may be missing or refuse, as in a private window or a sandbox. */
export function readSaved(): Saved | null {
  try {
    const text = localStorage.getItem(KEY);
    const v = text ? (JSON.parse(text) as Saved) : null;
    return v && Array.isArray(v.calls) && STEPS.includes(v.step) ? v : null;
  } catch {
    return null;
  }
}

function write(v: Saved | null) {
  try {
    if (v) localStorage.setItem(KEY, JSON.stringify(v));
    else localStorage.removeItem(KEY);
  } catch {
    // It is only a convenience.
  }
}

export const fromPhoto = (site: TwinState | null) => site?.layout.provenance.kind === "camera_model";

/**
 * A taped side that was typed wrong stretches a photo in one direction, and the height
 * that the engine asks for hardly shows it. So the longest size in each direction of
 * the floor is asked too, until one of that direction has been checked.
 */
export function floorChecks(site: TwinState): Question[] {
  if (!fromPhoto(site) || !site.sizes_confirmed) return [];
  const best: (Measurement | null)[] = [null, null];
  const known = [false, false];
  for (const m of site.measurements) {
    if (!["station_length", "station_width", "gap_width"].includes(m.kind)) continue;
    const [a, b] = m.line;
    const axis = Math.abs(b[0] - a[0]) >= Math.abs(b[1] - a[1]) ? 0 : 1;
    if (m.status.state === "corrected" || m.status.state === "confirmed") known[axis] = true;
    else if (m.value_m > (best[axis]?.value_m ?? 0)) best[axis] = m;
  }
  return best.flatMap((m, axis) => (m && !known[axis] ? [{ measurement_id: m.id, prompt: "", why: FLOOR_CHECK, urgency: 1 }] : []));
}

export const FLOOR_CHECK = "A height alone doesn't show whether both sides of your tape were typed right.";

/** Questions that are still open, the ones that set the scale first. */
export function openQuestions(s: AppState): Question[] {
  if (!s.site) return [];
  return [...floorChecks(s.site), ...s.site.questions].filter((q) => !s.skipped.includes(q.measurement_id));
}

export const isScale = (q: Question) => /^(room:length|room:width|reference:)/.test(q.measurement_id);

export function findSize(site: TwinState | null, id: string | null): Measurement | null {
  return site?.measurements.find((m) => m.id === id) ?? null;
}

/** What the owner does, and what the engine makes of it. */
export class App {
  readonly store = createStore<AppState>(() => ({ ...EMPTY }));
  private writing: AbortController | null = null;

  constructor(readonly engine: Engine) {}

  private get = () => this.store.getState();
  private set = (s: Partial<AppState>) => this.store.setState(s);

  /** Runs one request with the bar on, and turns its failure into words. */
  private async run<T>(what: Busy["what"], about: number, f: () => Promise<T>): Promise<T | null> {
    if (this.get().busy) return null;
    this.set({ busy: { what, since: performance.now(), about }, error: null });
    try {
      return await f();
    } catch (e) {
      if (!(e instanceof Cancelled)) this.set({ error: e instanceof Error ? e.message : String(e) });
      return null;
    } finally {
      this.set({ busy: null });
    }
  }

  private save() {
    const s = this.get();
    if (!(this.engine instanceof WasmEngine) || !s.site) return;
    write({ step: s.step, demo: s.demo, skipped: s.skipped, tape: s.tape, calls: [...this.engine.saved()] });
  }

  /** Goes on where the owner was before the page was closed. */
  async resume(): Promise<void> {
    const saved = readSaved();
    if (this.engine instanceof WasmEngine) {
      if (!saved || saved.calls.length === 0) return;
      const engine = this.engine;
      const demo = DEMOS.find((d) => d.id === saved.demo);
      this.set({ expect: demo?.size ?? null, demo: saved.demo });
      const site = await this.run("back", (demo?.seconds ?? 2) * 1.4, () => {
        engine.restore(saved.calls);
        return engine.call<TwinState>("state");
      });
      if (!site) {
        write(null);
        this.set({ ...EMPTY, error: this.get().error });
        return;
      }
      this.set({ site, skipped: saved.skipped, tape: saved.tape ?? {}, expect: null });
      await this.go(site.sizes_confirmed || saved.step === "scan" ? saved.step : "sizes");
      return;
    }
    const site = await this.engine.call<TwinState>("state").catch(() => null);
    if (!site) return;
    const scene = site.layout.provenance;
    this.set({ site, demo: scene.kind === "simulated" ? scene.scene : null });
    await this.go(saved?.step ?? "sizes");
  }

  async startDemo(id: string): Promise<void> {
    const demo = DEMOS.find((d) => d.id === id);
    if (!demo || this.get().busy) return;
    this.leave();
    this.set({ ...EMPTY, demo: id, expect: demo.size });
    const r = await this.run("scan", demo.seconds, () => this.engine.call<StartResult>("start_demo", { scene: id }));
    if (!r) {
      this.set({ expect: null, demo: null });
      return;
    }
    this.set({ site: r.state, cloud: r.cloud ?? null, arriving: true, expect: null });
    this.save();
  }

  /** The scan has been shown. */
  arrived() {
    if (this.get().arriving) this.set({ arriving: false, cloud: null });
  }

  markPhoto(on: boolean) {
    this.leave();
    this.set({ ...EMPTY, photo: on });
  }

  /** Sends the marked photo. Returns what the engine said against it, if anything. */
  async startPhotos(scan: object, tape: Record<string, number> = {}): Promise<string | null> {
    if (this.get().busy) return null;
    this.set({ busy: { what: "photo", since: performance.now(), about: 1 }, error: null });
    try {
      const r = await this.engine.call<StartResult>("start_photos", { scan });
      this.set({ ...EMPTY, site: r.state, step: "sizes", tape });
      this.nextQuestion();
      this.save();
      return null;
    } catch (e) {
      this.set({ busy: null });
      if (e instanceof Cancelled) return null;
      return e instanceof Error ? e.message : String(e);
    }
  }

  startOver() {
    this.leave();
    write(null);
    this.set({ ...EMPTY });
  }

  stop() {
    const c = this.get().chat;
    this.writing?.abort();
    // While Claude writes, the engine has nothing to do with it.
    if (!c?.running || c.writing === 0) this.engine.cancel();
  }

  async go(step: StepId): Promise<void> {
    const s = this.get();
    if (s.busy || !this.can(step)) return;
    if (step === "run" && s.step !== "run") return this.openRun();
    if (step !== "run") this.leave();
    this.set({ step, studio: null, job: null, thing: null, size: null, work: false });
    if (step === "sizes") this.nextQuestion();
    if (step === "robots") await this.setUp();
    this.save();
  }

  /** Whether a step can be opened yet. */
  can(step: StepId): boolean {
    const { site, arriving } = this.get();
    if (step === "scan") return true;
    if (!site || arriving) return false;
    if (step === "sizes") return true;
    return site.sizes_confirmed && !!site.proposal;
  }

  private leave() {
    this.writing?.abort();
    this.get().player?.close();
    if (this.get().player) this.set({ player: null });
  }

  private nextQuestion() {
    this.set({ size: openQuestions(this.get())[0]?.measurement_id ?? null, thing: null });
  }

  look(size: string | null) {
    this.set({ size, error: null });
  }

  pickThing(id: string | null) {
    this.set({ thing: id, size: id ? `station:${id}:length` : null, error: null });
    if (!id) this.nextQuestion();
  }

  skip(id: string) {
    this.set({ skipped: [...this.get().skipped, id] });
    this.nextQuestion();
    this.save();
  }

  /** Takes a size from the owner. `null` means that it looks right. */
  async answer(id: string, metres: number | null): Promise<void> {
    const before = this.get();
    const site = await this.run("sizes", before.demo === "large_plant" ? 4 : 0.6, () =>
      this.engine.call<TwinState>("answer", metres === null ? { id, looks_right: true } : { id, measured_m: metres }),
    );
    if (site) this.took(site, id);
  }

  async takeBack(id: string): Promise<void> {
    const site = await this.run("sizes", 0.6, () => this.engine.call<TwinState>("clear_answer", { id }));
    if (site) this.took(site, null);
  }

  private took(site: TwinState, id: string | null) {
    const thing = this.get().thing;
    const skipped = id ? [...new Set([...this.get().skipped, id])] : this.get().skipped;
    // A size that is in dispute has to be asked again.
    const again = site.sizes_confirmed ? skipped : skipped.filter((s) => !site.questions.some((q) => q.measurement_id === s && isScale(q)) || site.measurements.some((m) => m.id === s && m.status.state === "corrected"));
    this.set({ site, skipped: again, setup: null });
    if (!thing) this.nextQuestion();
    // Two tapes that disagree: the last one is the first to look at again.
    if (id && !site.sizes_confirmed && !this.get().size) this.set({ size: id });
    this.save();
  }

  describeWork(on: boolean) {
    this.set({ work: on, size: null, thing: null });
    if (!on) this.nextQuestion();
  }

  async setBrief(brief: object): Promise<boolean> {
    const site = await this.run("robots", 1, () => this.engine.call<TwinState>("set_brief", { brief }));
    if (site) this.set({ site, setup: null });
    this.save();
    return site !== null;
  }

  /** Asks who stands where. No time passes in it. While Claude is at work its box stays on screen. */
  private async setUp(): Promise<void> {
    if (this.get().setup) return;
    const ask = () => this.engine.call<PlayResult>("simulate", { hours: 0, track_s: [0, 0] });
    const setup = await (this.get().step === "run" ? ask() : this.run("robots", 0.6, ask));
    if (setup) this.set({ setup });
  }

  pickJob(job: string | null) {
    this.set({ job, studio: null });
  }

  openStudio(job: string | null) {
    this.set({ studio: job });
  }

  /** The program that does a job now: a kept one, or the standard one. */
  program(job: string): Plan | null {
    const s = this.get();
    return s.site?.programs.find((p) => p.job_id === job) ?? s.setup?.plans.find((p) => p.job_id === job) ?? null;
  }

  /** Lets the made-to-measure robot do a job, or the bought one again. */
  async useOwn(job: string, own: boolean): Promise<void> {
    const s = this.get();
    const plan = this.program(job);
    const concept = s.site?.proposal?.assignments.find((a) => a.job_id === job)?.concept;
    if (!plan || !concept) return;
    if (!own) {
      const programs = await this.run("robots", 0.4, () => this.engine.call<Plan[]>("forget_program", { job_id: job }));
      if (programs && s.site) this.set({ site: { ...s.site, programs }, setup: null });
      return this.setUp();
    }
    const out = await this.run("shift", s.demo === "large_plant" ? 60 : 3, () =>
      this.engine.call<AuthorOutcome>("try_program", { plan: { ...plan, id: `${job}-own`, robot_id: concept.id, units: 1 } }),
    );
    if (!out) return;
    if (out.accepted && out.plan) await this.keepProgram(out.plan);
    else this.set({ error: out.note });
  }

  private async keepProgram(plan: Plan): Promise<void> {
    const s = this.get();
    if (!s.site) return;
    this.set({ site: { ...s.site, programs: [...s.site.programs.filter((p) => p.job_id !== plan.job_id), plan] }, setup: null });
    await this.setUp();
    this.save();
  }

  private async openRun(): Promise<void> {
    await this.setUp();
    const s = this.get();
    if (!s.site || !s.setup) return;
    this.set({ step: "run", job: null, studio: null, size: null, thing: null });
    this.save();
  }

  /** Called by the scene when robots stand ready. */
  attach(player: Player) {
    this.set({ player });
  }

  async export(job: string, format: "vda5050" | "nav2" | "urscript" | "urdf"): Promise<string> {
    try {
      return format === "urdf"
        ? await this.engine.call<string>("design_file", { job_id: job })
        : await this.engine.call<string>("export", { job_id: job, format });
    } catch (e) {
      if (e instanceof EngineError) return e.message;
      throw e;
    }
  }

  /** Claude changes the program of a job until the engine accepts it. */
  async tell(writer: Writer, job: string, wish: string): Promise<void> {
    if (this.get().chat?.running || this.get().busy) return;
    const before = this.program(job);
    this.writing = new AbortController();
    this.get().player?.play(false);
    const chat: Chat = { job, running: true, writing: 1, rounds: [], before, trouble: null, done: null };
    this.set({ chat });
    const change = (c: Partial<Chat>) => this.set({ chat: { ...this.get().chat!, ...c } });
    try {
      const out = await changeProgram({
        engine: this.engine,
        writer,
        job,
        current: before,
        wish,
        signal: this.writing.signal,
        onRound: (rounds) => change({ rounds, writing: 0 }),
        onWriting: (n) => change({ writing: n }),
      });
      change({ running: false, writing: 0, done: out.accepted });
      const plan = out.rounds[out.rounds.length - 1]?.plan;
      if (out.accepted && plan) await this.keepProgram(plan);
    } catch (e) {
      const why = e instanceof WriterError ? e.trouble : e instanceof Cancelled ? "stopped" : "failed";
      change({ running: false, writing: 0, trouble: why, done: false });
    }
  }

  clearError() {
    this.set({ error: null });
  }
}
