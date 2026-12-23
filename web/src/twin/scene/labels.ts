import { Vector3 } from "three";
import type { Stage } from "./stage";

export interface Label {
  readonly el: HTMLElement;
  /** Engine coordinates. */
  at: [number, number, number];
  /** Higher ones stay when there is no room for all. */
  rank: number;
  /** Shown wherever it is, even on top of another label. */
  keep?: boolean;
  /** Pixels above the point. */
  lift?: number;
  hidden?: boolean;
}

interface Slot extends Label {
  w: number;
  h: number;
  slot: number;
  shown: boolean;
}

/** Tries these places round the point: x and y in label sizes. */
const PLACES: [number, number][] = [
  [0, 0],
  [0, -1.15],
  [0.62, -0.35],
  [-0.62, -0.35],
  [0, 1.5],
];

/** HTML labels that follow points of the model and keep out of each other's way. */
export class Labels {
  /** Corners of page elements that lie over the canvas: left, top, right, bottom of each. */
  avoid: number[] = [];
  /** Highest rank first. */
  private items: Slot[] = [];
  private readonly v = new Vector3();
  private readonly taken: number[] = [];
  private px = 0;
  private py = 0;

  constructor(
    private readonly host: HTMLElement,
    private readonly stage: Stage,
  ) {}

  add(label: Label): Label {
    const slot = label as Slot;
    slot.w = slot.h = 0;
    slot.slot = 0;
    slot.shown = false;
    label.el.style.visibility = "hidden";
    this.host.append(label.el);
    const at = this.items.findIndex((s) => s.rank < slot.rank);
    this.items.splice(at < 0 ? this.items.length : at, 0, slot);
    this.stage.touch();
    return label;
  }

  remove(label: Label | null | undefined) {
    if (!label) return;
    label.el.remove();
    this.items = this.items.filter((s) => s !== label);
  }

  /** Call after the text of a label has changed. */
  resized(label: Label) {
    (label as Slot).w = 0;
    this.stage.touch();
  }

  place() {
    const { camera } = this.stage;
    const free = this.stage.free();
    const boxes = this.taken;
    boxes.length = 0;
    for (const v of this.avoid) boxes.push(v);
    const sorted = this.items;
    // Read all sizes first: reading after writing would lay out the page again.
    for (const s of sorted) {
      if (s.w === 0 && !s.hidden) {
        s.w = s.el.offsetWidth;
        s.h = s.el.offsetHeight;
      }
    }
    // Only so many name plates fit before the model disappears behind them.
    let room = Math.max(5, Math.floor((free.w * free.h) / 48000));
    for (const s of sorted) {
      const v = this.v.set(s.at[0], s.at[2], -s.at[1]).project(camera);
      const x = ((v.x + 1) / 2) * this.stage.width;
      const y = ((1 - v.y) / 2) * this.stage.height;
      const near = v.z < 1 && x > free.x - 30 && x < free.x + free.w + 30 && y > free.y - 10 && y < free.y + free.h + 20;
      const k = !s.hidden && near && (s.rank >= 50 || room > 0) ? this.room(s, x, y - (s.lift ?? 10), free) : -1;
      if (k < 0) {
        if (s.shown) s.el.style.visibility = "hidden";
        s.shown = false;
        continue;
      }
      s.slot = k;
      if (s.rank < 50) room--;
      this.corner(s, k, x, y - (s.lift ?? 10), free);
      boxes.push(this.px, this.py, this.px + s.w, this.py + s.h);
      s.el.style.transform = `translate(${this.px.toFixed(1)}px,${this.py.toFixed(1)}px)`;
      if (!s.shown) s.el.style.visibility = "visible";
      s.shown = true;
    }
  }

  dispose() {
    for (const s of this.items) s.el.remove();
    this.items = [];
  }

  private corner(s: Slot, k: number, x: number, y: number, free: { x: number; w: number }) {
    const left = x - s.w / 2 + PLACES[k][0] * s.w;
    this.px = Math.min(Math.max(left, free.x + 6), free.x + free.w - s.w - 6);
    this.py = y - s.h + PLACES[k][1] * s.h;
  }

  /** First place without an overlap, trying the last one first so that labels don't jump. */
  private room(s: Slot, x: number, y: number, free: { x: number; y: number; w: number; h: number }): number {
    for (let i = 0; i <= PLACES.length; i++) {
      const k = i === 0 ? s.slot : i - 1;
      this.corner(s, k, x, y, free);
      const l = this.px;
      const t = this.py;
      if (!s.keep && (t < free.y || t + s.h > free.y + free.h)) continue;
      let clear = true;
      for (let b = 0; b < this.taken.length; b += 4) {
        const box = this.taken;
        if (l < box[b + 2] + 3 && l + s.w > box[b] - 3 && t < box[b + 3] + 2 && t + s.h > box[b + 1] - 2) {
          clear = false;
          break;
        }
      }
      if (clear) return k;
    }
    return s.keep ? s.slot : -1;
  }
}
