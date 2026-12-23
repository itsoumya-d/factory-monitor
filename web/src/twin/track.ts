import { ROBOT_STATE, type Cast, type SimRun, type TrackFrame } from "./types";

const PER_MOBILE = 6;

/** A stretch of the recorded shift in flat arrays, so that playing it makes no garbage. */
export interface Track {
  /** First second, seconds between frames, number of frames. */
  start: number;
  every: number;
  count: number;
  mobiles: number;
  people: number;
  pallets: number;
  /** Values per arm, the last one being "holds an item". */
  armSizes: number[];
  m: Float32Array;
  a: Float32Array;
  p: Float32Array;
  n: Uint16Array;
}

export function packTrack(frames: TrackFrame[]): Track {
  const first = frames[0];
  const armSizes = first?.arms.map((v) => v.length) ?? [];
  const perArms = armSizes.reduce((s, v) => s + v, 0);
  const t: Track = {
    start: first?.t_s ?? 0,
    every: frames.length > 1 ? (frames[frames.length - 1].t_s - first.t_s) / (frames.length - 1) : 0.2,
    count: frames.length,
    mobiles: first?.mobiles.length ?? 0,
    people: first?.people.length ?? 0,
    pallets: first?.pallets.length ?? 0,
    armSizes,
    m: new Float32Array(frames.length * (first?.mobiles.length ?? 0) * PER_MOBILE),
    a: new Float32Array(frames.length * perArms),
    p: new Float32Array(frames.length * (first?.people.length ?? 0) * 2),
    n: new Uint16Array(frames.length * (first?.pallets.length ?? 0)),
  };
  let [im, ia, ip, ip2] = [0, 0, 0, 0];
  for (const f of frames) {
    for (const r of f.mobiles) for (let k = 0; k < PER_MOBILE; k++) t.m[im++] = r[k];
    for (const arm of f.arms) for (const v of arm) t.a[ia++] = v;
    for (const q of f.people) {
      t.p[ip++] = q[0];
      t.p[ip++] = q[1];
    }
    for (const n of f.pallets) t.n[ip2++] = n;
  }
  return t;
}

/** Everything that moves, at one instant. Reused from frame to frame. */
export interface Moment {
  t: number;
  mobiles: { x: number; y: number; yaw: number; battery: number; loaded: boolean; state: number; speed: number }[];
  arms: { q: number[]; holding: boolean }[];
  people: { x: number; y: number }[];
  pallets: number[];
}

export function emptyMoment(cast: Cast): Moment {
  return {
    t: 0,
    mobiles: cast.mobiles.map(() => ({ x: 0, y: 0, yaw: 0, battery: 1, loaded: false, state: 0, speed: 0 })),
    arms: cast.arms.map((a) => ({ q: new Array<number>(a.joints).fill(0), holding: false })),
    people: Array.from({ length: cast.people }, () => ({ x: 0, y: 0 })),
    pallets: cast.pallets.map(() => 0),
  };
}

const mix = (a: number, b: number, k: number) => a + (b - a) * k;

/** Between two headings the short way round. */
export function mixAngle(a: number, b: number, k: number): number {
  let d = (b - a) % (2 * Math.PI);
  if (d > Math.PI) d -= 2 * Math.PI;
  if (d < -Math.PI) d += 2 * Math.PI;
  return a + d * k;
}

/** Fills `out` with the state at second `t`. Positions are blended, states are not. */
export function sampleTrack(track: Track, t: number, out: Moment): Moment {
  out.t = t;
  if (track.count === 0) return out;
  const at = Math.min(Math.max((t - track.start) / track.every, 0), track.count - 1);
  const i = Math.floor(at);
  const j = Math.min(i + 1, track.count - 1);
  const k = at - i;
  for (let r = 0; r < track.mobiles; r++) {
    const a = (i * track.mobiles + r) * PER_MOBILE;
    const b = (j * track.mobiles + r) * PER_MOBILE;
    const m = track.m;
    const o = out.mobiles[r];
    o.x = mix(m[a], m[b], k);
    o.y = mix(m[a + 1], m[b + 1], k);
    o.yaw = mixAngle(m[a + 2], m[b + 2], k);
    o.battery = mix(m[a + 3], m[b + 3], k);
    o.loaded = m[a + 4] > 0.5;
    o.state = m[a + 5];
    o.speed = Math.hypot(m[b] - m[a], m[b + 1] - m[a + 1]) / track.every;
  }
  const perArms = track.a.length / track.count;
  let offset = 0;
  for (let r = 0; r < track.armSizes.length; r++) {
    const n = track.armSizes[r];
    const o = out.arms[r];
    for (let v = 0; v < n - 1; v++) {
      o.q[v] = mix(track.a[i * perArms + offset + v], track.a[j * perArms + offset + v], k);
    }
    o.holding = track.a[i * perArms + offset + n - 1] > 0.5;
    offset += n;
  }
  for (let r = 0; r < track.people; r++) {
    const a = (i * track.people + r) * 2;
    const b = (j * track.people + r) * 2;
    out.people[r].x = mix(track.p[a], track.p[b], k);
    out.people[r].y = mix(track.p[a + 1], track.p[b + 1], k);
  }
  for (let r = 0; r < track.pallets; r++) out.pallets[r] = track.n[i * track.pallets + r];
  return out;
}

/** Counts up to every frame, so that a scrubbed view can show totals at once. */
export interface Tally {
  stops: Uint16Array;
  /** Items put on pallets so far. */
  stacked: Uint32Array;
  /** Closest a moving robot has come to a person so far, metres between their edges. */
  closest: Float32Array;
}

export interface Totals {
  stops: number;
  stacked: number;
  closest: number;
}

/**
 * Counts from the frames, which come five times a second and in whole millimetres. The
 * engine looks more often, so its own totals at the end of the stretch, when they are
 * known, have the last word.
 */
export function tally(track: Track, cast: Cast, before?: Totals, after?: Omit<Totals, "stacked">): Tally {
  const out: Tally = {
    stops: new Uint16Array(track.count),
    stacked: new Uint32Array(track.count),
    closest: new Float32Array(track.count),
  };
  let stops = before?.stops ?? 0;
  let stacked = before?.stacked ?? 0;
  let closest = before?.closest ?? Infinity;
  const row = track.mobiles * PER_MOBILE;
  // Turning on the spot is moving too, as the engine sees it.
  const moved = (i: number, a: number) =>
    i > 0 &&
    (Math.hypot(track.m[a] - track.m[a - row], track.m[a + 1] - track.m[a + 1 - row]) >= 4e-4 ||
      Math.abs(mixAngle(track.m[a + 2 - row], track.m[a + 2], 1) - track.m[a + 2 - row]) >= 4e-4);
  for (let i = 0; i < track.count; i++) {
    for (let r = 0; r < track.mobiles; r++) {
      const a = i * row + r * PER_MOBILE;
      const was = i > 0 ? track.m[a + 5 - row] : ROBOT_STATE.idle;
      // Waiting for somebody to pass before it sets off is no stop.
      if (track.m[a + 5] === ROBOT_STATE.stoppedForPerson && was !== ROBOT_STATE.stoppedForPerson && (moved(i, a) || moved(i - 1, a - row))) stops++;
      // People squeeze past robots that stand still. Only a moving one counts.
      if (!moved(i, a)) continue;
      const { size_m, load_m } = cast.mobiles[r];
      const full = track.m[a + 4] > 0.5;
      const long = full ? Math.max(size_m[0], load_m[0]) : size_m[0];
      const wide = full ? Math.max(size_m[1], load_m[1]) : size_m[1];
      for (let q = 0; q < track.people; q++) {
        const b = (i * track.people + q) * 2;
        const d = toBox(
          track.p[b] - track.m[a],
          track.p[b + 1] - track.m[a + 1],
          track.m[a + 2],
          long / 2,
          wide / 2,
        );
        closest = Math.min(closest, Math.max(0, d - cast.person_radius_m));
      }
    }
    for (let r = 0; r < track.pallets; r++) {
      const n = track.n[i * track.pallets + r];
      const was = i > 0 ? track.n[(i - 1) * track.pallets + r] : i === 0 && before ? n : 0;
      if (n > was) stacked += n - was;
    }
    out.stops[i] = stops;
    out.stacked[i] = stacked;
    out.closest[i] = closest;
  }
  if (after) {
    for (let i = 0; i < track.count; i++) {
      out.stops[i] = Math.min(out.stops[i], after.stops);
      out.closest[i] = Math.max(out.closest[i], after.closest);
    }
    const last = track.count - 1;
    out.stops[last] = after.stops;
    out.closest[last] = after.closest;
  }
  return out;
}

/** Distance from a point (relative to the centre) to a turned rectangle. */
function toBox(dx: number, dy: number, yaw: number, hl: number, hw: number): number {
  const [s, c] = [Math.sin(yaw), Math.cos(yaw)];
  const u = Math.abs(c * dx + s * dy) - hl;
  const v = Math.abs(c * dy - s * dx) - hw;
  return Math.hypot(Math.max(u, 0), Math.max(v, 0));
}

export function frameAt(track: Track, t: number): number {
  return Math.min(Math.max(Math.floor((t - track.start) / track.every), 0), track.count - 1);
}

/** Seconds at which each arm grips and lets go: [grip, let go, grip, ...]. */
export function gripTimes(track: Track, arm: number): number[] {
  const perArms = track.a.length / Math.max(track.count, 1);
  const offset = track.armSizes.slice(0, arm).reduce((s, v) => s + v, 0) + (track.armSizes[arm] ?? 1) - 1;
  const out: number[] = [];
  let was = 0;
  for (let i = 0; i < track.count; i++) {
    const now = track.a[i * perArms + offset] > 0.5 ? 1 : 0;
    if (now !== was) out.push(track.start + i * track.every);
    // An item already in the hand at the start was gripped before.
    if (i === 0 && now) out[0] = track.start - 1;
    was = now;
  }
  return out;
}

/** Items that have come to an arm by second `t`: the first at 0, then one every `every` s. */
export const arrivedBy = (t: number, every: number) => Math.floor(t / every + 1e-6) + 1;

/**
 * How many items were taken before this stretch. The track doesn't say, but the queue is
 * empty at some moment in any quarter of an hour in which the arm keeps up.
 */
export function takenBefore(track: Track, grips: number[], every: number): number {
  if (track.start < 1) return 0;
  let least = arrivedBy(track.start, every);
  let taken = 0;
  for (let i = 0; i < grips.length; i += 2) {
    taken++;
    least = Math.min(least, arrivedBy(Math.max(grips[i], track.start), every) - taken);
  }
  return Math.max(0, least);
}

export interface Clip {
  run: SimRun;
  track: Track;
  tally: Tally;
}
