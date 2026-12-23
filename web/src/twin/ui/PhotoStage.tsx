"use client";

import { useLayoutEffect, useRef, useState } from "react";
import { useStore } from "zustand";
import type { StoreApi } from "zustand/vanilla";
import { type Draft, grab, type Grip, move, tap, wantsPoint } from "../marks";
import type { P2 } from "../types";

export interface MarkState {
  draft: Draft;
  /** Earlier drafts, for undo. */
  past: Draft[];
}

export type MarkStore = StoreApi<MarkState>;

/** Changes the marks and remembers how they were. */
export function change(store: MarkStore, f: (d: Draft) => Draft, keep = true) {
  store.setState((s) => {
    const draft = f(s.draft);
    if (draft === s.draft) return s;
    return { draft, past: keep ? [...s.past.slice(-60), s.draft] : s.past };
  });
}

const LOUPE = 148;

const path = (p: P2[], closed: boolean) => p.map((q, i) => `${i ? "L" : "M"}${q[0]} ${q[1]}`).join("") + (closed ? "Z" : "");

/** The photo with its marks. A press shows a large loupe, and letting go sets the point. */
export function PhotoStage({ store, box }: { store: MarkStore; box: { top: number; right: number; bottom: number; left: number } }) {
  const draft = useStore(store, (s) => s.draft);
  const frame = useRef<HTMLDivElement>(null);
  const [aim, setAim] = useState<{ at: P2; x: number; y: number; shown: number; over: number; grip: Grip | null } | null>(null);
  const start = useRef<Draft | null>(null);
  const [shown, setShown] = useState(390);
  const p = draft.photos[draft.at];
  const has = p !== undefined;
  useLayoutEffect(() => {
    const el = frame.current;
    if (!el) return;
    const read = () => setShown(Math.max(el.clientWidth, 100));
    read();
    const watch = new ResizeObserver(read);
    watch.observe(el);
    return () => watch.disconnect();
  }, [has]);
  if (!p) return null;

  const read = (e: React.PointerEvent) => {
    const r = (frame.current as HTMLDivElement).getBoundingClientRect();
    const k = p.width / r.width;
    const [x, y] = [e.clientX - r.left, e.clientY - r.top];
    const clamp = (v: number, max: number) => Math.min(Math.max(v, 0), max);
    const at: P2 = [clamp(x * k, p.width), clamp(y * k, p.height)];
    return { at, x: clamp(x, r.width), y: clamp(y, r.height), shown: r.width, over: frame.current?.offsetTop ?? 0 };
  };

  const down = (e: React.PointerEvent) => {
    if (!e.isPrimary) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    const a = read(e);
    // While points are still being set, a neighbour must not catch the finger.
    const grip = grab(draft, a.at, ((wantsPoint(draft) ? 12 : 28) * p.width) / a.shown);
    start.current = draft;
    setAim({ ...a, grip });
  };
  const drag = (e: React.PointerEvent) => {
    if (!aim || !e.currentTarget.hasPointerCapture(e.pointerId)) return;
    const a = read(e);
    setAim({ ...a, grip: aim.grip });
    if (aim.grip) change(store, (d) => move(d, aim.grip as Grip, a.at), false);
  };
  const up = (e: React.PointerEvent) => {
    if (!aim) return;
    const a = read(e);
    const from = start.current;
    if (aim.grip && from) store.setState((s) => ({ draft: move(s.draft, aim.grip as Grip, a.at), past: [...s.past.slice(-60), from] }));
    else change(store, (d) => tap(d, a.at));
    setAim(null);
  };

  /** The cross can be moved with the arrow keys too, finely with Shift. */
  const key = (e: React.KeyboardEvent) => {
    const by = e.shiftKey ? 1 : 12;
    const step: Record<string, P2> = { ArrowLeft: [-by, 0], ArrowRight: [by, 0], ArrowUp: [0, -by], ArrowDown: [0, by] };
    const r = (frame.current as HTMLDivElement).getBoundingClientRect();
    const k = r.width / p.width;
    const now: P2 = aim?.at ?? [p.width / 2, p.height / 2];
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      if (aim) change(store, (d) => tap(d, now));
      return;
    }
    const s = step[e.key];
    if (!s) return;
    e.preventDefault();
    const at: P2 = [Math.min(Math.max(now[0] + s[0], 0), p.width), Math.min(Math.max(now[1] + s[1], 0), p.height)];
    setAim({ at, x: at[0] * k, y: at[1] * k, shown: r.width, over: frame.current?.offsetTop ?? 0, grip: null });
  };

  // One CSS pixel, so that marks are equally large on every screen.
  const unit = p.width / shown;
  const thing = draft.thing;
  const dots = (list: P2[], tone: string, on: boolean, name: (i: number) => string) =>
    list.map((q, i) => (
      <g key={i} className={`dot ${tone} ${on ? "on" : ""}`}>
        <circle cx={q[0]} cy={q[1]} r={(on ? 9 : 4) * unit} strokeWidth={2 * unit} />
        {on && (
          <text x={q[0]} y={q[1]} fontSize={13 * unit} dy="0.35em">
            {name(i)}
          </text>
        )}
      </g>
    ));
  // The loupe stays above the finger, over the edge of the photo if need be.
  const z = 1.9; // CSS pixels of the loupe for one pixel of the photo
  const above = aim ? aim.y + aim.over > LOUPE + 40 : true;
  return (
    <div className="tw-photo" style={{ paddingTop: box.top, paddingRight: box.right, paddingBottom: box.bottom, paddingLeft: box.left }}>
      <div
        ref={frame}
        className="tw-frame"
        style={{ aspectRatio: `${p.width}/${p.height}`, width: `min(100cqw, ${(100 * p.width) / p.height}cqh)` }}
        tabIndex={0}
        role="application"
        aria-label="Your photo. Move the cross with the arrow keys and set a point with Enter."
        onKeyDown={key}
        onBlur={() => setAim(null)}
        onPointerDown={down}
        onPointerMove={drag}
        onPointerUp={up}
        onPointerCancel={() => setAim(null)}
        data-testid="photo"
      >
        {/* eslint-disable-next-line @next/next/no-img-element -- a local photo that never leaves the page */}
        <img src={p.url} alt="Your photo" draggable={false} />
        <svg viewBox={`0 0 ${p.width} ${p.height}`} aria-hidden="true">
          {p.clear.length > 0 && <path className="clear" d={path(p.clear, p.closed)} strokeWidth={2.5 * unit} fillOpacity={p.closed ? 0.3 : 0} />}
          {p.rect.length > 0 && <path className="rect" d={path(p.rect, p.rect.length === 4)} strokeWidth={3 * unit} />}
          {p.rect.length === 4 &&
            draft.stage === "floor" &&
            (["A", "B"] as const).map((n, i) => {
              const [a, b] = [p.rect[i], p.rect[i + 1]];
              return (
                <text key={n} className="side" x={(a[0] + b[0]) / 2} y={(a[1] + b[1]) / 2} fontSize={25 * unit} strokeWidth={6 * unit} dy="0.35em">
                  {n}
                </text>
              );
            })}
          {p.things.map((t, i) => (
            <g key={i} className={i === thing ? "thing on" : "thing"}>
              {t.base.length > 1 && <path d={path(t.base, false)} strokeWidth={2.5 * unit} />}
              {t.top && t.base[1] && <path d={path([t.base[1], t.top], false)} strokeWidth={2.5 * unit} />}
              {t.base.length === 3 && (
                <text className="name" x={t.base[1][0]} y={t.base[1][1] + 25 * unit} fontSize={15 * unit} strokeWidth={4 * unit}>
                  {t.label}
                </text>
              )}
            </g>
          ))}
          {dots(p.rect, "tape", draft.stage === "floor", (i) => String(i + 1))}
          {draft.stage === "clear" && dots(p.clear, "floor", true, (i) => String(i + 1))}
          {p.things.map((t, i) => (
            <g key={i}>
              {dots(t.base, "part", i === thing, (k) => String(k + 1))}
              {t.top && dots([t.top], "part", i === thing, () => "T")}
            </g>
          ))}
        </svg>
        {aim && (
          <div
            className="tw-loupe"
            style={{
              width: LOUPE,
              height: LOUPE,
              left: Math.min(Math.max(aim.x - LOUPE / 2, -8), aim.shown - LOUPE + 8),
              top: above ? aim.y - LOUPE - 30 : aim.y + 44,
              backgroundImage: `url("${p.url}")`,
              backgroundSize: `${p.width * z}px ${p.height * z}px`,
              backgroundPosition: `${LOUPE / 2 - aim.at[0] * z}px ${LOUPE / 2 - aim.at[1] * z}px`,
            }}
          />
        )}
      </div>
    </div>
  );
}
