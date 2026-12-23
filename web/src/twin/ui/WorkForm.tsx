"use client";

import { useState } from "react";
import type { App, AppState } from "../app";
import { buildBrief, newWork, type Work, workTrouble } from "../brief";
import type { TwinState } from "../types";
import { Icon, Lead } from "./bits";

const WHAT: { kind: Work["kind"]; name: string }[] = [
  { kind: "carry", name: "Carry things" },
  { kind: "stack", name: "Stack on a pallet" },
  { kind: "machine", name: "Fill and empty a machine" },
];

const number = (text: string) => Number(text.replace(",", "."));

/** "What work is done here?" for a hall that came from a photo. */
export function WorkForm({ app, s, site }: { app: App; s: AppState; site: TwinState }) {
  const [works, setWorks] = useState<Work[]>(() => {
    if (s.works) return s.works.works;
    const [a, b] = site.layout.stations.filter((s) => s.kind !== "tank" && s.kind !== "office");
    return [{ ...newWork(1), from: a?.id ?? "", to: b?.id ?? "" }];
  });
  const [rest, setRest] = useState(s.works?.rest ?? "240");
  const [bad, setBad] = useState<{ id: string; why: string } | null>(null);
  const places = site.layout.stations;
  const set = (id: string, change: Partial<Work>) => {
    setBad(null);
    setWorks((w) => w.map((x) => (x.id === id ? { ...x, ...change } : x)));
  };
  const done = async () => {
    for (const w of works) {
      const why = workTrouble(w);
      if (why) return setBad({ id: w.id, why });
    }
    const people = number(rest) > 0 ? [{ label: "Other work by hand", minutes: number(rest) }] : [];
    app.store.setState({ works: { works, rest } });
    if (await app.setBrief(buildBrief(site.site, works, places, people))) await app.go("robots");
  };
  const place = (w: Work, key: "from" | "to", text: string, only?: (k: string) => boolean) => (
    <label htmlFor={`${w.id}-${key}`}>
      {text}
      <select id={`${w.id}-${key}`} value={w[key]} onChange={(e) => set(w.id, { [key]: e.target.value })}>
        <option value="">Choose</option>
        {places
          .filter((s) => !only || only(s.kind))
          .map((s) => (
            <option key={s.id} value={s.id}>
              {s.label}
            </option>
          ))}
      </select>
    </label>
  );
  const amount = (w: Work, id: string, text: string, value: number, use: (v: number) => Partial<Work>) => (
    <label htmlFor={`${w.id}-${id}`}>
      {text}
      <input id={`${w.id}-${id}`} inputMode="decimal" autoComplete="off" defaultValue={value} onChange={(e) => set(w.id, use(number(e.target.value)))} />
    </label>
  );
  return (
    <>
      <button type="button" className="tw-back" onClick={() => app.describeWork(false)}>
        <Icon name="back" size={18} />
        Back to the sizes
      </button>
      <Lead more="Tell me about the lifting and carrying. I look for robots for that.">What work is done here?</Lead>
      {works.map((w, i) => (
        <fieldset key={w.id} className="tw-form tw-work">
          <legend>Job {i + 1}</legend>
          <div className="tw-chips" role="group" aria-label="Kind of work">
            {WHAT.map((k) => (
              <button type="button" key={k.kind} className="text" aria-pressed={w.kind === k.kind} onClick={() => set(w.id, { kind: k.kind })}>
                {k.name}
              </button>
            ))}
          </div>
          <div className="tw-form two">
            {place(w, "from", w.kind === "machine" ? "Which machine?" : "From")}
            {w.kind !== "machine" && place(w, "to", w.kind === "stack" ? "To which pallet?" : "To", w.kind === "stack" ? (k) => k === "pallet_spot" : undefined)}
          </div>
          <label htmlFor={`${w.id}-what`}>
            What is moved?
            <input id={`${w.id}-what`} value={w.what} autoComplete="off" placeholder="Boxes" onChange={(e) => set(w.id, { what: e.target.value })} />
          </label>
          <div className="tw-form two">
            {amount(w, "kg", "One weighs, in kg", w.kg, (kg) => ({ kg }))}
            {amount(w, "hour", "How many an hour?", w.perHour, (perHour) => ({ perHour }))}
          </div>
          <div className="tw-form three">
            {amount(w, "l", "Long, cm", w.cm[0], (v) => ({ cm: [v, w.cm[1], w.cm[2]] }))}
            {amount(w, "w", "Wide, cm", w.cm[1], (v) => ({ cm: [w.cm[0], v, w.cm[2]] }))}
            {amount(w, "h", "High, cm", w.cm[2], (v) => ({ cm: [w.cm[0], w.cm[1], v] }))}
          </div>
          {amount(w, "min", "Minutes that people spend on it in a shift", w.minutes, (minutes) => ({ minutes }))}
          {bad?.id === w.id && (
            <p className="tw-bad" role="alert">
              {bad.why}
            </p>
          )}
          {works.length > 1 && (
            <button type="button" className="tw-btn small" onClick={() => setWorks((x) => x.filter((y) => y.id !== w.id))}>
              <Icon name="bin" size={18} />
              Remove this job
            </button>
          )}
        </fieldset>
      ))}
      <button type="button" className="tw-btn" onClick={() => setWorks((w) => [...w, { ...newWork(Math.max(...w.map((x) => Number(x.id.slice(5)))) + 1), from: w[0].from, to: w[0].to }])}>
        <Icon name="plus" size={20} />
        Another job
      </button>
      <div className="tw-form">
        <label htmlFor="tw-rest">
          Minutes of other work by hand in a shift
          <input id="tw-rest" inputMode="decimal" autoComplete="off" value={rest} onChange={(e) => setRest(e.target.value)} />
        </label>
        <p className="tw-soft">I count it, so that the share of the robots is honest.</p>
      </div>
      <button type="button" className="tw-btn go wide" onClick={() => void done()} data-testid="work-done">
        Choose robots
      </button>
    </>
  );
}
