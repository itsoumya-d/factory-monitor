import { describe, expect, it } from "vitest";
import { floorChecks } from "@/twin/app";
import { DEMOS, layoutOf } from "@/twin/demos";
import { addPhoto, addThing, closeClear, type Draft, dropThing, emptyDraft, floorCorners, grab, move, nextHint, placeOf, tap, toScan } from "@/twin/marks";
import { project, SAMPLE_RECT, SAMPLE_VIEW, sampleOf } from "@/twin/sample";
import type { Measurement, P2, TwinState } from "@/twin/types";

const photo = { url: "x", width: 1280, height: 960 };
const start = addPhoto(emptyDraft, photo);
const taps = (d: Draft, points: P2[]) => points.reduce(tap, d);
const RECT: P2[] = [[400, 800], [800, 800], [700, 500], [500, 500]];

describe("marking a photo", () => {
  it("asks for one point after the other and takes no more than it needs", () => {
    expect(nextHint(start)).toContain("first corner");
    const d = taps(start, [...RECT, [1, 1]]);
    expect(d.photos[0].rect).toEqual(RECT);
    expect(nextHint(d)).toContain("two sides");
    const clear = taps({ ...d, stage: "clear" }, [[1, 1], [2, 2]]);
    // Two points make no outline.
    expect(closeClear(clear).photos[0].closed).toBe(false);
    const closed = closeClear(tap(clear, [3, 1]));
    expect(closed.photos[0].closed).toBe(true);
    expect(tap(closed, [9, 9])).toBe(closed);
  });

  it("walks through the corners and the top of a machine", () => {
    let d = addThing(start, " Oven 1 ", "machine");
    expect(nextHint(d)).toBe("Tap the left corner of Oven 1, where it meets the floor.");
    d = taps(d, [[1, 5], [2, 6], [3, 5]]);
    expect(nextHint(d)).toContain("Now its top");
    d = tap(d, [2, 1]);
    expect(d.photos[0].things[0]).toEqual({ label: "Oven 1", kind: "machine", base: [[1, 5], [2, 6], [3, 5]], top: [2, 1] });
    expect(nextHint(d)).toBe("Oven 1 is marked.");
    // A place for a pallet is flat.
    const flat = taps(addThing(start, "Pallet", "pallet_spot"), [[1, 5], [2, 6], [3, 5], [2, 1]]);
    expect(flat.photos[0].things[0].top).toBeNull();
    expect(dropThing(d, 0).photos[0].things).toHaveLength(0);
  });

  it("picks up the nearest point of the step on screen and moves only that", () => {
    const d = taps(start, RECT);
    const g = grab(d, [795, 790], 30);
    expect(g).toEqual({ list: "rect", index: 1 });
    expect(move(d, g!, [810, 805]).photos[0].rect).toEqual([RECT[0], [810, 805], RECT[2], RECT[3]]);
    expect(grab(d, [600, 650], 30)).toBeNull();
    expect(grab({ ...d, stage: "clear" }, [795, 790], 30)).toBeNull();
  });

  it("puts the taped corners on the floor the right way round", () => {
    // Anticlockwise from above: near left, near right, far right, far left.
    expect(floorCorners(RECT, 2, 1.5)).toEqual([[0, 0], [2, 0], [2, 1.5], [0, 1.5]]);
    // Tapped the other way round, the floor must not come out mirrored.
    expect(floorCorners([...RECT].reverse(), 2, 1.5)).toEqual([[0, 0], [2, 0], [2, -1.5], [0, -1.5]]);
  });

  it("says what is missing, and where", () => {
    expect(toScan(emptyDraft, "f")).toMatchObject({ stage: "floor" });
    const rect = taps(start, RECT);
    expect(toScan(rect, "f")).toMatchObject({ missing: expect.stringContaining("both taped sides") });
    const sides: Draft = { ...rect, sides: ["2", "150 cm"] };
    expect(toScan(sides, "f")).toMatchObject({ stage: "clear" });
    const clear = closeClear(taps({ ...sides, stage: "clear" }, RECT));
    expect(toScan(clear, "f")).toMatchObject({ stage: "things" });
    // An unfinished machine doesn't count.
    expect(toScan(tap(addThing(clear, "Oven", "machine"), [1, 1]), "f")).toMatchObject({ stage: "things" });
  });

  it("builds the request, with one id for every thing", () => {
    let d: Draft = closeClear(taps({ ...taps(start, RECT), sides: ["2", "1,5"], stage: "clear" }, RECT));
    for (let i = 0; i < 2; i++) d = taps(addThing(d, "Oven", "machine"), [[1, 5], [2, 6], [3, 5], [2, 1]]);
    d = tap(addThing(d, "Half done", "machine"), [1, 1]);
    const r = toScan(d, "Mine") as { scan: { photos: { floor_marks: unknown[]; things: { id: string; top_over: number }[] }[] } };
    expect(r.scan.photos[0].floor_marks[2]).toEqual({ pixel: [700, 500], floor_m: [2, 1.5] });
    expect(r.scan.photos[0].things.map((t) => t.id)).toEqual(["oven", "oven_2"]);
    expect(r.scan.photos[0].things[0].top_over).toBe(1);
  });

  it("leads to the marks that the engine complains about", () => {
    const d = addThing(start, "Leak rig", "machine");
    expect(placeOf("The top of Leak rig is not straight above its foot.", d)).toEqual({ stage: "things", thing: 0, at: 0 });
    expect(placeOf("The clear floor crosses itself.", d)).toMatchObject({ stage: "clear" });
    expect(placeOf("The floor marks don't fit each other.", d)).toMatchObject({ stage: "floor" });
  });
});

describe("the made-up photo", () => {
  const sample = sampleOf("x", layoutOf(DEMOS[0]));

  it("looks at its target through the middle of the picture", () => {
    const [x, y] = project(SAMPLE_VIEW.target);
    expect([x, y]).toEqual([expect.closeTo(640, 6), expect.closeTo(480, 6)]);
    // The wall on the right of the camera is on the right of the picture.
    expect(project([5, 7, 0])[0]).toBeGreaterThan(x);
  });

  it("brings marks that make a whole request", () => {
    let d: Draft = { ...addPhoto(emptyDraft, photo), sides: sample.sides };
    for (const stage of ["floor", "clear", "things"] as const) d = sample.mark({ ...d, stage });
    const r = toScan(d, "f") as { scan: { photos: { floor_marks: { pixel: P2; floor_m: P2 }[]; things: { base: P2[]; top: P2 }[] }[] } };
    const [p] = r.scan.photos;
    expect(p.floor_marks.map((m) => m.floor_m)).toEqual([[0, 0], [1.6, 0], [1.6, 2], [0, 2]]);
    for (const q of [...p.floor_marks.map((m) => m.pixel), ...p.things.flatMap((t) => [...t.base, t.top])]) {
      expect(q[0]).toBeGreaterThan(0);
      expect(q[0]).toBeLessThan(1280);
      expect(q[1]).toBeGreaterThan(0);
      expect(q[1]).toBeLessThan(960);
    }
    // Left to right, and the top above the foot.
    for (const t of p.things) {
      expect(t.base[0][0]).toBeLessThan(t.base[2][0]);
      expect(t.top[1]).toBeLessThan(t.base[1][1]);
    }
    expect(SAMPLE_RECT.max[0] - SAMPLE_RECT.min[0]).toBe(2);
    expect(sample.tape["station:leak_test_rig:height"]).toBe(1.7);
  });
});

describe("checks of a photo along the floor", () => {
  const m = (id: string, kind: string, value_m: number, to: P2, state = "raw") => ({ id, kind, subject: "s", value_m, line: [[0, 0, 0], [...to, 0]], status: { state } }) as unknown as Measurement;
  const site = (measurements: Measurement[], kind = "camera_model") =>
    ({ sizes_confirmed: true, measurements, layout: { provenance: { kind } } }) as unknown as TwinState;

  it("asks for the longest size in each direction that no tape has touched", () => {
    const all = [m("h", "station_height", 1.7, [0, 0], "corrected"), m("x1", "station_length", 1.3, [1.3, 0]), m("x2", "gap_width", 2.1, [2.1, 0]), m("y1", "station_width", 0.9, [0, 0.9])];
    expect(floorChecks(site(all)).map((q) => q.measurement_id)).toEqual(["x2", "y1"]);
    expect(floorChecks(site([...all, m("y2", "station_length", 0.4, [0, 0.4], "corrected")])).map((q) => q.measurement_id)).toEqual(["x2"]);
    expect(floorChecks(site(all, "simulated"))).toEqual([]);
  });
});
