import { addThing, closeClear, type Draft, idOf } from "./marks";
import type { LayoutView, Measurement, P2, P3, Station } from "./types";

/**
 * The made-up photo of the workshop. Its camera is known, so the right marks and the
 * lengths of a pretend tape are known too.
 */
export interface Sample {
  url: string;
  width: number;
  height: number;
  sides: [string, string];
  /** Sets the marks of the stage on screen, as an example. */
  mark(d: Draft): Draft;
  /** What a pretend tape reads for a size of this photo. */
  tape(m: Measurement): number | undefined;
}

export const SAMPLE_VIEW = { width: 1280, height: 960, eye: [10.9, 3.4, 2.3] as P3, target: [5.8, 3.4, 0.2] as P3, across: 70 };
/** The taped rectangle on the floor. */
export const SAMPLE_RECT = { min: [5.7, 2.6] as P2, max: [7.7, 4.2] as P2 };
const CLEAR: P2[] = [[8, 1.5], [8, 5.3], [7.32, 5.3], [7.32, 4.43], [5.5, 4.43], [5.5, 2.42], [7.02, 2.42], [7.02, 1.5]];
const MARKED = ["test_rig", "packing_table"];

/** Where a point of the hall is in the photo. */
export function project([x, y, z]: P3): P2 {
  const { width, height, eye, target, across } = SAMPLE_VIEW;
  const f = width / 2 / Math.tan((across * Math.PI) / 360);
  const unit = (v: P3): P3 => {
    const l = Math.hypot(...v);
    return [v[0] / l, v[1] / l, v[2] / l];
  };
  const dot = (a: P3, b: P3) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
  const d = unit([target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]]);
  const r = unit([d[1], -d[0], 0]);
  const u: P3 = [r[1] * d[2] - r[2] * d[1], r[2] * d[0] - r[0] * d[2], r[0] * d[1] - r[1] * d[0]];
  const q: P3 = [x - eye[0], y - eye[1], z - eye[2]];
  return [width / 2 + (f * dot(q, r)) / dot(q, d), height / 2 - (f * dot(q, u)) / dot(q, d)];
}

const box = (s: Station) => ({
  min: [s.footprint.center[0] - s.footprint.half[0], s.footprint.center[1] - s.footprint.half[1]] as P2,
  max: [s.footprint.center[0] + s.footprint.half[0], s.footprint.center[1] + s.footprint.half[1]] as P2,
});

/** Left, nearest and right corner of a thing, as the camera sees them. */
function seen(s: Station): P2[] {
  const { min, max } = box(s);
  const c: P2[] = [min, [max[0], min[1]], max, [min[0], max[1]]];
  const [ex, ey] = SAMPLE_VIEW.eye;
  const near = c.reduce((b, p, i) => (Math.hypot(p[0] - ex, p[1] - ey) < Math.hypot(c[b][0] - ex, c[b][1] - ey) ? i : b), 0);
  const three = [c[(near + 3) % 4], c[near], c[(near + 1) % 4]];
  return project([...three[0], 0])[0] < project([...three[2], 0])[0] ? three : three.reverse();
}

export function sampleOf(url: string, l: LayoutView): Sample {
  const things = MARKED.flatMap((id) => l.stations.find((s) => s.id === id) ?? []);
  const { min, max } = SAMPLE_RECT;
  // Anticlockwise from above, starting at the near side.
  const rect: P2[] = [[max[0], min[1]], max, [min[0], max[1]], min];
  const [a, b] = things.map(box);
  const tape = (m: Measurement) => {
    if (m.kind === "gap_width") return b.min[1] - a.max[1];
    // The engine names things after what the owner calls them.
    const thing = things.find((t) => idOf(t.label) === m.subject);
    if (!thing) return undefined;
    if (m.kind === "station_height") return thing.height_m;
    if (m.kind !== "station_length" && m.kind !== "station_width") return undefined;
    // Which side the engine calls the length is up to it, so go by where it runs. The
    // rectangle's first side, x on the photo's floor, runs along y of the hall.
    const [from, to] = m.line;
    const axis = Math.abs(to[0] - from[0]) > Math.abs(to[1] - from[1]) ? 1 : 0;
    const { min, max } = box(thing);
    return max[axis] - min[axis];
  };
  return {
    url,
    width: SAMPLE_VIEW.width,
    height: SAMPLE_VIEW.height,
    sides: [String(max[1] - min[1]).slice(0, 4), String(max[0] - min[0])],
    tape,
    mark(d) {
      const put = (change: Partial<Draft["photos"][number]>): Draft => ({ ...d, photos: d.photos.map((x, i) => (i === d.at ? { ...x, ...change } : x)) });
      if (d.stage === "floor") return put({ rect: rect.map((c) => project([...c, 0])) });
      if (d.stage === "clear") return closeClear(put({ clear: CLEAR.map((c) => project([...c, 0])) }));
      let out = d;
      for (const s of things) {
        out = addThing(out, s.label, s.kind);
        const n = out.thing;
        const three = seen(s);
        out = {
          ...out,
          thing: null,
          photos: out.photos.map((x, i) =>
            i === out.at ? { ...x, things: x.things.map((t, k) => (k === n ? { ...t, base: three.map((c) => project([...c, 0])), top: project([...three[1], s.height_m]) } : t)) } : x,
          ),
        };
      }
      return out;
    },
  };
}
