"use client";

import { createContext, type ReactNode, useContext, useEffect, useRef, useState } from "react";
import { amount, checkName, hasBar } from "../words";
import type { Check } from "../types";

/** Reads the main line of each screen aloud when the owner turned it on. */
export const Voice = createContext(false);

export const canSpeak = () => typeof window !== "undefined" && "speechSynthesis" in window;

export function say(text: string) {
  if (!canSpeak()) return;
  window.speechSynthesis.cancel();
  const u = new SpeechSynthesisUtterance(text);
  u.lang = "en-IN";
  u.rate = 0.98;
  window.speechSynthesis.speak(u);
}

/** The one line that matters now, with an optional second one that explains it. */
export function Lead({ children, more }: { children: string; more?: string | null }) {
  const voice = useContext(Voice);
  useEffect(() => {
    if (voice) say(more ? `${children} ${more}` : children);
  }, [voice, children, more]);
  return (
    <div className="tw-lead">
      <h2>{children}</h2>
      {more && <p>{more}</p>}
    </div>
  );
}

const PATHS = {
  scan: "M4 8V6a2 2 0 0 1 2-2h2M16 4h2a2 2 0 0 1 2 2v2M20 16v2a2 2 0 0 1-2 2h-2M8 20H6a2 2 0 0 1-2-2v-2M12 8.5a3.5 3.5 0 1 0 0 7 3.5 3.5 0 0 0 0-7Z",
  sizes: "M3 9h18v7H3zM7 9v3M11 9v4M15 9v3M19 9v0",
  robots: "M3 15h18v3H3zM6 18v2M18 18v2M7 15V9l5-4 4 3M16 8v3",
  run: "M8 5.5v13l10.5-6.5z",
  pause: "M8 5v14M16 5v14",
  back: "M14.5 5.5 8 12l6.5 6.5",
  next: "M9.5 5.5 16 12l-6.5 6.5",
  sound: "M4 9.5v5h3.5L12 18.5v-13L7.5 9.5zM15.5 9a4.2 4.2 0 0 1 0 6M18 6.5a7.8 7.8 0 0 1 0 11",
  mute: "M4 9.5v5h3.5L12 18.5v-13L7.5 9.5zM16 9.5l5 5M21 9.5l-5 5",
  home: "M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5",
  photo: "M4 7h3.5L9 5h6l1.5 2H20v12H4zM12 10a3.2 3.2 0 1 0 0 6.4 3.2 3.2 0 0 0 0-6.4Z",
  undo: "M8 5 4 9l4 4M4 9h10a5.5 5.5 0 0 1 0 11h-3",
  bin: "M5 7h14M10 7V4.5h4V7M7 7l1 13h8l1-13",
  copy: "M9 9h11v11H9zM15 9V4H4v11h5",
  plus: "M12 5v14M5 12h14",
  check: "m5 12.5 4.5 4.5L19 7.5",
} as const;

export function Icon({ name, size = 22 }: { name: keyof typeof PATHS; size?: number }) {
  return (
    <svg viewBox="0 0 24 24" width={size} height={size} aria-hidden="true" fill={name === "run" ? "currentColor" : "none"} stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
      <path d={PATHS[name]} />
    </svg>
  );
}

/** What a robot needs against what is there. */
export function Fit({ check }: { check: Check }) {
  const bad = check.verdict === "fail";
  const open = check.verdict === "unknown";
  if (!hasBar(check)) {
    return (
      <div className={`tw-fit ${bad ? "bad" : ""}`}>
        <div className="tw-fit-line">
          <span>{checkName(check)}</span>
          <b>{open ? "The maker doesn't say" : bad ? "No" : "Yes"}</b>
        </div>
      </div>
    );
  }
  const have = check.have ?? 0;
  const max = Math.min(Math.max(check.need, have), check.need * 2.4) * 1.06;
  const share = (v: number) => `${Math.min(100, (v / max) * 100)}%`;
  return (
    <div className={`tw-fit ${bad ? "bad" : ""}`}>
      <div className="tw-fit-line">
        <span>{checkName(check)}</span>
        <b>
          needs {amount(check.need, check.unit)}, has {amount(have, check.unit)}
        </b>
      </div>
      <div className="tw-fit-bar" aria-hidden="true">
        <i style={{ width: share(have) }} />
        <u style={{ left: share(check.need) }} />
      </div>
    </div>
  );
}

export function Ring({ share, children }: { share: number; children: ReactNode }) {
  const r = 52;
  const round = 2 * Math.PI * r;
  return (
    <div className="tw-ring">
      <svg viewBox="0 0 128 128" aria-hidden="true">
        <circle cx="64" cy="64" r={r} />
        <circle cx="64" cy="64" r={r} className="on" strokeDasharray={`${round * share} ${round}`} transform="rotate(-90 64 64)" />
      </svg>
      <strong>{children}</strong>
    </div>
  );
}

/** A bar that fills over the usual time and never claims to be done. */
export function Progress({ words, since, about, onStop }: { words: string[]; since: number; about: number; onStop: () => void }) {
  const [now, setNow] = useState(since);
  useEffect(() => {
    const id = setInterval(() => setNow(performance.now()), 200);
    return () => clearInterval(id);
  }, []);
  const s = Math.max(0, (now - since) / 1000);
  const k = 1 - Math.exp((-1.9 * s) / about);
  const word = words[Math.min(words.length - 1, Math.floor(k * 1.12 * words.length))];
  return (
    <div className="tw-wait" role="status">
      <Lead>{word}</Lead>
      <div className="tw-bar" aria-hidden="true">
        <i style={{ width: `${(k * 100).toFixed(1)}%` }} />
      </div>
      <p>
        {Math.round(s)} {Math.round(s) === 1 ? "second" : "seconds"} so far.{" "}
        {s > about * 1.6 ? "This device needs a little longer." : `It takes about ${Math.max(1, Math.round(about))}.`}
      </p>
      <button type="button" className="tw-btn" onClick={onStop}>
        Stop
      </button>
    </div>
  );
}

export function Copy({ text, label = "Copy" }: { text: string; label?: string }) {
  const [done, setDone] = useState<"" | "yes" | "no">("");
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setDone("yes");
    } catch {
      setDone("no");
    }
    clearTimeout(timer.current);
    timer.current = setTimeout(() => setDone(""), 2500);
  };
  return (
    <button type="button" className="tw-btn small" onClick={() => void copy()}>
      <Icon name="copy" size={18} />
      {done === "yes" ? "Copied" : done === "no" ? "Mark it and copy by hand" : label}
    </button>
  );
}

export function Fold({ title, children, open }: { title: string; children: ReactNode; open?: boolean }) {
  return (
    <details className="tw-fold" open={open}>
      <summary>{title}</summary>
      <div>{children}</div>
    </details>
  );
}
