"use client";

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";
import { App, type AppState, STEPS, type StepId } from "../app";
import { findClaude, type Writer } from "../claude";
import type { Engine } from "../engine";
import { emptyDraft } from "../marks";
import { Director } from "../scene/director";
import { takeSample } from "../scene/snapshot";
import type { Insets } from "../scene/stage";
import { canSpeak, Icon, Progress, Voice } from "./bits";
import { PhotoFlow } from "./PhotoFlow";
import { type MarkState, type MarkStore, PhotoStage } from "./PhotoStage";
import { RobotsStep } from "./RobotsStep";
import { RunStep } from "./RunStep";
import { ScanStep } from "./ScanStep";
import { SizesStep } from "./SizesStep";
import { WorkForm } from "./WorkForm";

const NAMES: Record<StepId, string> = { scan: "Scan", sizes: "Sizes", robots: "Robots", run: "Run" };

const WAIT: Record<string, string[]> = {
  scan: ["The cameras look round the hall.", "They measure how far away everything is.", "I put all the pictures together.", "I look for machines, doors and gaps."],
  back: ["I get your factory back.", "I scan it again.", "I put your sizes back in."],
  photo: ["I measure your photo."],
  sizes: ["I work out all the other sizes.", "I look for robots that fit.", "I look for the best ways."],
  robots: ["I put the robots in place."],
  shift: ["I play a whole shift with this robot.", "I check that it touches nothing.", "I check that it keeps up."],
};

/** "dark" or "light" from the page, or from the system when the page doesn't say. */
function useDark(fixed?: "dark" | "light"): boolean {
  const [dark, setDark] = useState(fixed === "dark");
  useEffect(() => {
    if (fixed) return setDark(fixed === "dark");
    const media = matchMedia("(prefers-color-scheme: dark)");
    const read = () => {
      const set = document.documentElement.dataset.theme;
      setDark(set === "dark" || (set !== "light" && media.matches));
    };
    read();
    const watch = new MutationObserver(read);
    watch.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
    media.addEventListener("change", read);
    return () => {
      watch.disconnect();
      media.removeEventListener("change", read);
    };
  }, [fixed]);
  return dark;
}

export interface TwinAppProps {
  engine: Engine;
  /** Said once at the top of the first panel, such as that the server is away. */
  note?: string;
  theme?: "dark" | "light";
  /** Someone who writes programs. Left out, the page looks for Claude itself. */
  writer?: Writer | null;
}

export function TwinApp({ engine, note, theme, writer: given }: TwinAppProps) {
  const [app] = useState(() => new App(engine));
  const s = useStore(app.store);
  const dark = useDark(theme);
  const [director, setDirector] = useState<Director | null>(null);
  const [broken, setBroken] = useState(false);
  const [lost, setLost] = useState(false);
  const [voice, setVoice] = useState(false);
  const [writer, setWriter] = useState<Writer | null | undefined>(given);
  const [marks] = useState(() => createStore<MarkState>(() => ({ draft: emptyDraft, past: [] })));
  const [free, setFree] = useState<Insets>({ top: 0, right: 0, bottom: 0, left: 0 });
  const stage = useRef<HTMLDivElement>(null);
  const labels = useRef<HTMLDivElement>(null);
  const rail = useRef<HTMLElement>(null);
  const panel = useRef<HTMLElement>(null);

  useEffect(() => {
    if (!stage.current || !labels.current) return;
    let d: Director;
    try {
      d = new Director(app, stage.current, labels.current);
    } catch {
      setBroken(true);
      return;
    }
    d.stage.onLost = setLost;
    setDirector(d);
    // For tests: frame counts and the like.
    (window as unknown as { __twin?: unknown }).__twin = { app, director: d };
    void app.resume();
    return () => {
      d.dispose();
      setDirector(null);
    };
  }, [app]);

  useEffect(() => () => engine.dispose(), [engine]);
  useEffect(() => director?.theme(dark), [director, dark]);
  useEffect(() => {
    if (given === undefined) void findClaude().then(setWriter);
  }, [given]);

  const sample = Object.keys(s.tape).length > 0;
  const made = s.site?.layout.provenance.kind === "simulated" || s.demo !== null;
  const tag = made || sample;

  // The scene keeps clear of the panel, and its labels of everything else on the page.
  useLayoutEffect(() => {
    if (!director || !panel.current || !rail.current) return;
    const [p, r] = [panel.current, rail.current];
    const measure = () => {
      const box = (stage.current as HTMLElement).getBoundingClientRect();
      const [a, b] = [p.getBoundingClientRect(), r.getBoundingClientRect()];
      const below = a.width > box.width * 0.75;
      const top = b.bottom - box.top + 6;
      const insets = below ? { top, right: 0, bottom: Math.max(0, box.bottom - a.top) + 4, left: 0 } : { top, right: box.right - a.left, bottom: 12, left: 0 };
      director.stage.labels.avoid = [...(stage.current as HTMLElement).parentElement!.querySelectorAll(".tw-made,.tw-tools")].flatMap((e) => {
        const q = e.getBoundingClientRect();
        return [q.left - box.left, q.top - box.top, q.right - box.left, q.bottom - box.top];
      });
      director.stage.setInsets(insets);
      director.stage.touch();
      setFree(insets);
    };
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(p);
    watch.observe(r);
    watch.observe(stage.current as HTMLElement);
    return () => watch.disconnect();
  }, [director, tag, s.photo]);

  return (
    <Voice.Provider value={voice}>
      <div className="tw" data-look={dark ? "dark" : "light"}>
        <div className="tw-stage" ref={stage} role="img" aria-label={describe(s)} />
        <div className="tw-labels" ref={labels} />
        {s.photo && <PhotoStage store={marks} box={free} />}
        <nav className="tw-steps" ref={rail} aria-label="Steps">
          {STEPS.map((id) => (
            <button type="button" key={id} aria-current={s.step === id ? "step" : undefined} disabled={!app.can(id) || !!s.busy} onClick={() => void app.go(id)}>
              <Icon name={id} size={20} />
              {NAMES[id]}
            </button>
          ))}
        </nav>
        <div className="tw-tools">
          {!s.photo && (
            <button type="button" className="tw-icon" aria-label="See everything" onClick={() => director?.factory.home()}>
              <Icon name="home" />
            </button>
          )}
          {canSpeak() && (
            <button type="button" className="tw-icon" aria-label="Read aloud" aria-pressed={voice} onClick={() => setVoice(!voice)}>
              <Icon name={voice ? "sound" : "mute"} />
            </button>
          )}
        </div>
        {tag && <div className="tw-made">{sample ? "Made-up photo" : "Made-up factory"}</div>}
        <Sheet refTo={panel} key="sheet" top={`${s.step}/${s.job}/${s.studio}/${s.thing}/${s.photo}/${s.work}`}>
          {broken && (
            <p className="tw-bad" role="alert">
              This browser can&apos;t draw in 3D, so the model stays empty. The questions and answers still work.
            </p>
          )}
          {note && s.step === "scan" && !s.busy && !s.site && <p className="tw-note-line">{note}</p>}
          {s.error && (
            <p className="tw-bad" role="alert">
              {s.error}
            </p>
          )}
          {s.busy ? <Progress words={WAIT[s.busy.what]} since={s.busy.since} about={s.busy.about} onStop={() => app.stop()} /> : <Step app={app} s={s} director={director} writer={writer} marks={marks} />}
        </Sheet>
        {lost && (
          <div className="tw-lost" role="alert">
            <p>The picture was lost. It comes back by itself, or when you load the page again.</p>
          </div>
        )}
      </div>
    </Voice.Provider>
  );
}

function Step({ app, s, director, writer, marks }: { app: App; s: AppState; director: Director | null; writer: Writer | null | undefined; marks: MarkStore }) {
  if (s.photo) return <PhotoFlow app={app} store={marks} sample={() => director && takeSample(director.stage)} />;
  switch (s.step) {
    case "scan":
      return <ScanStep app={app} s={s} />;
    case "sizes":
      return s.site && s.work ? <WorkForm app={app} s={s} site={s.site} /> : <SizesStep app={app} s={s} />;
    case "robots":
      return <RobotsStep app={app} s={s} director={director} />;
    case "run":
      return <RunStep app={app} s={s} writer={writer} />;
  }
}

/** What the picture shows, for those who can't see it. */
function describe(s: AppState): string {
  const l = s.site?.layout;
  if (!l) return "An empty table with cameras in the corners.";
  const [w, d] = [l.bounds.max[0] - l.bounds.min[0], l.bounds.max[1] - l.bounds.min[1]];
  return `A model of a hall, ${w.toFixed(0)} by ${d.toFixed(0)} metres, with ${l.stations.map((x) => x.label).join(", ")}.`;
}

/** Panel at the side, or a sheet at the bottom that can be pulled up and down on a phone. */
function Sheet({ children, refTo, top }: { children: React.ReactNode; refTo: React.RefObject<HTMLElement | null>; top: string }) {
  const [size, setSize] = useState<"low" | "half" | "tall">("half");
  const body = useRef<HTMLDivElement>(null);
  const from = useRef<{ y: number; h: number } | null>(null);
  const [pull, setPull] = useState<number | null>(null);

  // A new screen starts at its top.
  useEffect(() => {
    body.current?.scrollTo({ top: 0 });
    setSize((z) => (z === "low" ? "half" : z));
  }, [top]);

  const move = useCallback((e: React.PointerEvent) => {
    if (from.current) setPull(Math.min(Math.max(from.current.h + from.current.y - e.clientY, 60), window.innerHeight * 0.88));
  }, []);
  const drop = useCallback(
    (e: React.PointerEvent) => {
      const f = from.current;
      from.current = null;
      setPull(null);
      if (!f) return;
      const by = f.y - e.clientY;
      if (Math.abs(by) < 6) setSize((z) => (z === "half" ? "tall" : "half"));
      else {
        const share = (f.h + by) / window.innerHeight;
        setSize(share < 0.26 ? "low" : share < 0.62 ? "half" : "tall");
      }
    },
    [],
  );
  return (
    <section className="tw-panel" ref={refTo} data-size={size} style={pull === null ? undefined : { height: pull, transition: "none" }}>
      <button
        type="button"
        className="tw-grip"
        aria-label={size === "tall" ? "Make this smaller" : "Make this larger"}
        onPointerDown={(e) => {
          e.currentTarget.setPointerCapture(e.pointerId);
          from.current = { y: e.clientY, h: refTo.current?.offsetHeight ?? 300 };
        }}
        onPointerMove={move}
        onPointerUp={drop}
        onPointerCancel={drop}
        onKeyDown={(e) => {
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            setSize((z) => (z === "half" ? "tall" : "half"));
          }
        }}
      />
      <div className="tw-body" ref={body}>
        {children}
      </div>
    </section>
  );
}
