import { createStore } from "zustand/vanilla";
import type { Engine } from "./engine";
import { Cancelled } from "./engine";
import { type Clip, emptyMoment, frameAt, type Moment, packTrack, sampleTrack, tally } from "./track";
import type { Cast, Finding, Plan, PlayResult, SimReport } from "./types";

/** Seconds of the shift that are recorded at a time. */
export const CLIP_S = 900;
export const SPEEDS = [1, 4, 16, 60] as const;

export interface PlayerState {
  playing: boolean;
  speed: number;
  /** Second of the shift. */
  t: number;
  /** The quarter of an hour on screen. */
  clip: number;
  ready: boolean;
  /** A stretch is being worked out and playing waits for it. */
  waiting: boolean;
  stacked: number;
  queued: number;
  stops: number;
  closest: number | null;
  battery: number | null;
  /** The whole shift, when it is done. */
  shift: SimReport | null;
  shiftBusy: boolean;
  plans: Plan[];
  limits: string[];
  error: string | null;
  /** Milliseconds one simulated hour takes here. */
  msPerHour: number;
}

const START: PlayerState = {
  playing: false,
  speed: 4,
  t: 0,
  clip: 0,
  ready: false,
  waiting: false,
  stacked: 0,
  queued: 0,
  stops: 0,
  closest: null,
  battery: null,
  shift: null,
  shiftBusy: false,
  plans: [],
  limits: [],
  error: null,
  msPerHour: 0,
};

/** What the scene does for the player. */
export interface Screen {
  load(track: Clip["track"]): void;
  moment(now: Moment): void;
  /** Items waiting at all arms. */
  queued(): number;
}

/** Plays the simulated shift, a quarter of an hour at a time. */
export class Player {
  readonly store = createStore<PlayerState>(() => ({ ...START }));
  private clips = new Map<number, Clip>();
  private asked = new Map<number, Promise<void>>();
  private cast: Cast | null = null;
  private now: Moment | null = null;
  private t = 0;
  private shown = -1;
  private told = 0;
  private live = true;

  constructor(
    private readonly engine: Engine,
    private readonly screen: Screen,
    readonly hours: number,
  ) {}

  get robots(): Cast | null {
    return this.cast;
  }

  get end(): number {
    return this.hours * 3600;
  }

  /** Works out the first quarter of an hour, and then the whole shift in the background. */
  async open(): Promise<void> {
    try {
      const begin = performance.now();
      const first = await this.engine.call<PlayResult>("simulate", { hours: CLIP_S / 3600, track_s: [0, CLIP_S] });
      if (!this.live) return;
      const ms = performance.now() - begin;
      this.cast = first.run.cast;
      this.now = emptyMoment(this.cast);
      this.keep(0, first);
      this.store.setState({ ready: true, plans: first.plans, limits: first.limits, msPerHour: ms * (3600 / CLIP_S) });
      this.seek(0);
    } catch (e) {
      this.fail(e);
    }
  }

  /** The 8-hour result. The same run also gives the second quarter of an hour. */
  async shift(): Promise<void> {
    if (this.store.getState().shiftBusy || this.store.getState().shift) return;
    this.store.setState({ shiftBusy: true, error: null });
    const run = (async () => {
      const all = await this.engine.call<PlayResult>("simulate", { hours: this.hours, track_s: [CLIP_S, 2 * CLIP_S] });
      if (!this.live) return;
      this.keep(1, all);
      this.store.setState({ shift: all.run.report });
    })();
    if (!this.asked.has(1)) this.asked.set(1, run.catch(() => void this.asked.delete(1)));
    try {
      await run;
    } catch (e) {
      this.fail(e);
    } finally {
      if (this.live) this.store.setState({ shiftBusy: false });
    }
  }

  play(on = true) {
    if (!this.live) return;
    if (on && this.t >= this.end - 0.1) this.seek(0);
    this.store.setState({ playing: on });
  }

  speed(v: number) {
    this.store.setState({ speed: v });
  }

  /** Goes to a second of the shift. */
  seek(t: number) {
    if (!this.live) return;
    this.t = Math.min(Math.max(t, 0), this.end - 0.2);
    this.shown = -1;
    this.draw(true);
  }

  /** Moves on by `dt` seconds of real time. Returns whether anything moved. */
  tick(dt: number): boolean {
    const s = this.store.getState();
    if (!s.playing || !s.ready || !this.live) return false;
    const next = this.t + dt * s.speed;
    if (next >= this.end) {
      this.play(false);
      return false;
    }
    const i = Math.floor(next / CLIP_S);
    // The next stretch is asked for well before it is needed.
    if (next % CLIP_S > CLIP_S * 0.35) void this.fetch(i + 1);
    if (!this.clips.has(i)) {
      void this.fetch(i);
      if (!s.waiting) this.store.setState({ waiting: true });
      return false;
    }
    if (s.waiting) this.store.setState({ waiting: false });
    this.t = next;
    this.draw(false);
    return true;
  }

  close() {
    this.store.setState({ playing: false });
    this.live = false;
    this.clips.clear();
  }

  private fetch(i: number): Promise<void> {
    if (this.clips.has(i) || i * CLIP_S >= this.end || i < 0) return Promise.resolve();
    let p = this.asked.get(i);
    if (!p) {
      p = this.engine
        .call<PlayResult>("simulate", { hours: ((i + 1) * CLIP_S) / 3600, track_s: [i * CLIP_S, (i + 1) * CLIP_S] })
        .then((r) => {
          if (this.live) this.keep(i, r);
        })
        .catch((e) => {
          this.asked.delete(i);
          this.fail(e);
        });
      this.asked.set(i, p);
    }
    return p;
  }

  private keep(i: number, r: PlayResult) {
    const track = packTrack(r.run.frames);
    const cast = r.run.cast;
    const before = this.clips.get(i - 1);
    const last = before ? before.track.count - 1 : 0;
    let base = before ? { stacked: before.tally.stacked[last], stops: before.tally.stops[last], closest: before.tally.closest[last] } : undefined;
    if (!base && i > 0) {
      // Jumped ahead: what came before is the total of the run less this stretch.
      const own = tally(track, cast, { stacked: 0, stops: 0, closest: Infinity });
      const n = track.count - 1;
      base = {
        stacked: Math.max(0, r.run.report.items_stacked - own.stacked[n]),
        stops: Math.max(0, r.run.report.protective_stops - own.stops[n]),
        closest: r.run.report.closest_person_m ?? Infinity,
      };
    }
    const { simulated_s, protective_stops, closest_person_m } = r.run.report;
    const ends = Math.abs(simulated_s - (i + 1) * CLIP_S) < 1;
    const after = ends ? { stops: protective_stops, closest: closest_person_m ?? Infinity } : undefined;
    this.clips.set(i, { run: r.run, track, tally: tally(track, cast, base, after) });
    // A phone should not hold a whole shift.
    for (const k of [...this.clips.keys()]) {
      if (this.clips.size <= 5 || Math.abs(k - i) <= 2) continue;
      this.clips.delete(k);
      this.asked.delete(k);
    }
    this.shown = this.shown === i ? -1 : this.shown;
  }

  private draw(told: boolean) {
    const i = Math.floor(this.t / CLIP_S);
    const clip = this.clips.get(i);
    if (!clip || !this.now) {
      this.store.setState({ t: this.t, clip: i, waiting: true });
      void this.fetch(i).then(() => {
        if (this.live && Math.floor(this.t / CLIP_S) === i && this.clips.has(i)) {
          this.store.setState({ waiting: false });
          this.draw(true);
        }
      });
      return;
    }
    if (this.shown !== i) {
      this.shown = i;
      this.screen.load(clip.track);
    }
    this.screen.moment(sampleTrack(clip.track, this.t, this.now));
    const clock = performance.now();
    if (!told && clock - this.told < 120) return;
    this.told = clock;
    const f = frameAt(clip.track, this.t);
    const closest = clip.tally.closest[f];
    this.store.setState({
      t: this.t,
      clip: i,
      waiting: false,
      stacked: clip.tally.stacked[f],
      stops: clip.tally.stops[f],
      closest: Number.isFinite(closest) ? closest : null,
      queued: this.screen.queued(),
      battery: this.now.mobiles.length ? Math.min(...this.now.mobiles.map((m) => m.battery)) : null,
    });
  }

  private fail(e: unknown) {
    if (!this.live || e instanceof Cancelled) return;
    this.store.setState({ error: e instanceof Error ? e.message : String(e), playing: false, waiting: false });
  }
}

/** Findings that are the owner's business, mistakes first, each told once. */
export function mainFindings(r: SimReport): Finding[] {
  const seen = new Set<string>();
  return [...r.findings]
    .sort((a, b) => Number(b.severity === "error") - Number(a.severity === "error"))
    .filter((f) => f.code !== "run_too_short" && !seen.has(f.message) && seen.add(f.message));
}
