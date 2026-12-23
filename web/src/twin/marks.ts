import { parseMetres } from "./format";
import type { P2, StationKind } from "./types";

/** Marking a photo by hand: what was tapped, what comes next, and the request for the engine. */

export interface ThingDraft {
  label: string;
  kind: StationKind;
  /** Left, nearest and right corner where it meets the floor. */
  base: P2[];
  /** Straight above the nearest corner. */
  top: P2 | null;
}

export interface PhotoDraft {
  url: string;
  /** Size of the picture that all marks refer to. */
  width: number;
  height: number;
  /** Corners of the taped rectangle, in order round it. */
  rect: P2[];
  clear: P2[];
  closed: boolean;
  things: ThingDraft[];
}

export type MarkStage = "floor" | "clear" | "things";

export interface Draft {
  photos: PhotoDraft[];
  /** Photo on screen. */
  at: number;
  stage: MarkStage;
  /** Thing that is being marked. */
  thing: number | null;
  /** Taped sides as typed: from corner 1 to 2, and from 2 to 3. */
  sides: [string, string];
}

export const emptyDraft: Draft = { photos: [], at: 0, stage: "floor", thing: null, sides: ["", ""] };

export const addPhoto = (d: Draft, photo: Pick<PhotoDraft, "url" | "width" | "height">): Draft => ({
  ...d,
  photos: [...d.photos, { ...photo, rect: [], clear: [], closed: false, things: [] }],
  at: d.photos.length,
  stage: "floor",
  thing: null,
});

const edit = (d: Draft, change: (p: PhotoDraft) => Partial<PhotoDraft>): Draft => ({
  ...d,
  photos: d.photos.map((p, i) => (i === d.at ? { ...p, ...change(p) } : p)),
});

const editThing = (d: Draft, change: (t: ThingDraft) => Partial<ThingDraft>): Draft =>
  edit(d, (p) => ({ things: p.things.map((t, i) => (i === d.thing ? { ...t, ...change(t) } : t)) }));

const far = (a: P2, b: P2) => Math.hypot(a[0] - b[0], a[1] - b[1]);

/** The point a tap refers to: which list, and which place in it. */
export interface Grip {
  list: "rect" | "clear" | "base" | "top";
  index: number;
}

/** A point of the current stage near `at` that can be picked up. */
export function grab(d: Draft, at: P2, reach: number): Grip | null {
  const p = d.photos[d.at];
  if (!p) return null;
  const t = d.thing === null ? null : p.things[d.thing];
  const points: [Grip, P2][] =
    d.stage === "floor"
      ? p.rect.map((q, index) => [{ list: "rect", index }, q])
      : d.stage === "clear"
        ? p.clear.map((q, index) => [{ list: "clear", index }, q])
        : t
          ? [...t.base.map((q, index): [Grip, P2] => [{ list: "base", index }, q]), ...(t.top ? ([[{ list: "top", index: 0 }, t.top]] as [Grip, P2][]) : [])]
          : [];
  let best: Grip | null = null;
  let least = reach;
  for (const [g, q] of points) {
    if (far(q, at) < least) {
      least = far(q, at);
      best = g;
    }
  }
  return best;
}

export function move(d: Draft, g: Grip, to: P2): Draft {
  const put = (list: P2[]) => list.map((q, i) => (i === g.index ? to : q));
  if (g.list === "rect") return edit(d, (p) => ({ rect: put(p.rect) }));
  if (g.list === "clear") return edit(d, (p) => ({ clear: put(p.clear) }));
  return editThing(d, (t) => (g.list === "base" ? { base: put(t.base) } : { top: to }));
}

/** Takes the next point. Returns the same draft when no point is wanted. */
export function tap(d: Draft, at: P2): Draft {
  const p = d.photos[d.at];
  if (!p) return d;
  if (d.stage === "floor") return p.rect.length < 4 ? edit(d, () => ({ rect: [...p.rect, at] })) : d;
  if (d.stage === "clear") return p.closed ? d : edit(d, () => ({ clear: [...p.clear, at] }));
  const t = d.thing === null ? null : p.things[d.thing];
  if (!t) return d;
  if (t.base.length < 3) return editThing(d, () => ({ base: [...t.base, at] }));
  return t.top || t.kind === "pallet_spot" ? d : editThing(d, () => ({ top: at }));
}

export const closeClear = (d: Draft): Draft => edit(d, (p) => ({ closed: p.clear.length >= 3 }));
export const openClear = (d: Draft): Draft => edit(d, () => ({ closed: false }));

export function addThing(d: Draft, label: string, kind: StationKind): Draft {
  const n = d.photos[d.at]?.things.length ?? 0;
  return { ...edit(d, (p) => ({ things: [...p.things, { label: label.trim(), kind, base: [], top: null }] })), stage: "things", thing: n };
}

export const dropThing = (d: Draft, i: number): Draft => ({ ...edit(d, (p) => ({ things: p.things.filter((_, k) => k !== i) })), thing: null });

export const thingDone = (t: ThingDraft) => t.base.length === 3 && (t.top !== null || t.kind === "pallet_spot");

/** Whether the next tap sets a new point. */
export const wantsPoint = (d: Draft) => tap(d, [0, 0]) !== d;

/** What to do next, in one sentence. */
export function nextHint(d: Draft): string {
  const p = d.photos[d.at];
  if (!p) return "Choose a photo first.";
  if (d.stage === "floor") {
    return [
      "Tap the first corner of the taped rectangle.",
      "Go round. Tap the second corner.",
      "Now the third corner.",
      "And the last one.",
      "How long are the two sides that you taped?",
    ][p.rect.length];
  }
  if (d.stage === "clear") {
    if (p.closed) return "This is the floor that is clear.";
    if (p.clear.length === 0) return "Tap round the floor that is clear to walk on.";
    if (p.clear.length < 3) return "Go on, corner by corner.";
    return "Go right up to the feet of the machines. Then close it.";
  }
  const t = d.thing === null ? null : p.things[d.thing];
  if (!t) return p.things.length === 0 ? "What stands beside the clear floor?" : "Is there anything else?";
  if (t.base.length < 3) {
    return [`Tap the left corner of ${t.label}, where it meets the floor.`, "Now the corner nearest to you.", "Now its right corner."][t.base.length];
  }
  if (!t.top && t.kind !== "pallet_spot") return "Now its top, straight above the nearest corner.";
  return `${t.label} is marked.`;
}

/**
 * Floor position of the four corners. The first is the origin. The rectangle lies to the
 * left of its first side when the corners run anticlockwise, and to the right otherwise.
 */
export function floorCorners(rect: P2[], length: number, width: number): P2[] {
  let turn = 0;
  rect.forEach((a, i) => {
    const b = rect[(i + 1) % rect.length];
    turn += a[0] * b[1] - b[0] * a[1];
  });
  // In a picture y points down, so anticlockwise on the floor has a negative area.
  const side = turn < 0 ? width : -width;
  return [[0, 0], [length, 0], [length, side], [0, side]];
}

export const idOf = (label: string) => label.toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^_|_$/g, "") || "thing";

function ids(photos: PhotoDraft[]): Map<ThingDraft, string> {
  const out = new Map<ThingDraft, string>();
  const used = new Set<string>();
  for (const t of photos.flatMap((p) => p.things)) {
    const base = idOf(t.label);
    let id = base;
    for (let n = 2; used.has(id); n++) id = `${base}_${n}`;
    used.add(id);
    out.set(t, id);
  }
  return out;
}

/** The `PhotoScan` for the engine, or what is still missing. */
export function toScan(d: Draft, site: string): { scan: object } | { missing: string; stage: MarkStage } {
  const [length, width] = d.sides.map(parseMetres);
  if (d.photos.length === 0) return { missing: "Choose a photo first.", stage: "floor" };
  if (d.photos.some((p) => p.rect.length < 4)) return { missing: "Tap all four corners of the taped rectangle.", stage: "floor" };
  if (!length || !width) return { missing: "Type the length of both taped sides in metres.", stage: "floor" };
  if (d.photos.some((p) => p.clear.length < 3)) return { missing: "Tap round the clear floor.", stage: "clear" };
  if (d.photos.some((p) => !p.things.some(thingDone))) return { missing: "Mark at least one machine in each photo, so that a tape can check it.", stage: "things" };
  const names = ids(d.photos);
  return {
    scan: {
      site,
      photos: d.photos.map((p, i) => {
        const at = floorCorners(p.rect, length, width);
        return {
          id: String(i + 1),
          width: p.width,
          height: p.height,
          floor_marks: p.rect.map((pixel, k) => ({ pixel, floor_m: at[k] })),
          free_floor: p.clear,
          things: p.things.filter(thingDone).map((t) => ({ id: names.get(t), label: t.label, kind: t.kind, base: t.base, top: t.top ?? [0, 0], top_over: 1 })),
        };
      }),
    },
  };
}

/** Where the owner has to look when the engine refuses the marks. */
export function placeOf(message: string, d: Draft): Pick<Draft, "stage" | "thing" | "at"> {
  const photo = /photo (\d+)/i.exec(message);
  const at = photo ? Math.min(Number(photo[1]) - 1, d.photos.length - 1) : d.at;
  for (const [i, p] of d.photos.entries()) {
    const thing = p.things.findIndex((t) => t.label && message.includes(t.label));
    if (thing >= 0) return { stage: "things", thing, at: i };
  }
  if (/clear floor/i.test(message)) return { stage: "clear", thing: null, at };
  if (/no thing or door|Mark one there/i.test(message)) return { stage: "things", thing: null, at };
  return { stage: "floor", thing: null, at };
}
