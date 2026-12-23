"use client";

import { useEffect, useRef, useState } from "react";
import type { App, AppState } from "../app";
import { FLOOR_CHECK, findSize, floorChecks, fromPhoto, isScale, openQuestions } from "../app";
import { metres, parseMetres, plural } from "../format";
import type { MeasureKind, Measurement } from "../types";
import { claim, doubt, gapTo, whyAsk } from "../words";
import { Fold, Icon, Lead } from "./bits";

/** One size with its three answers. */
function Ask({ app, s, m, why, onSkip }: { app: App; s: AppState; m: Measurement; why: string | null; onSkip?: () => void }) {
  const [text, setText] = useState("");
  const [bad, setBad] = useState(false);
  const field = useRef<HTMLInputElement>(null);
  useEffect(() => {
    setText("");
    setBad(false);
  }, [m.id]);
  const site = s.site;
  if (!site) return null;
  const real = site.demo_tape[m.id] ?? s.tape[m.id];
  const taped = m.status.state === "corrected";
  const locked = m.kind === "reference" || (taped && real === undefined && !site.questions.some((q) => q.measurement_id === m.id) && m.subject === "room" && !s.demo);
  const use = () => {
    const v = parseMetres(text);
    if (v === null) {
      setBad(true);
      field.current?.focus();
      return;
    }
    void app.answer(m.id, v);
  };
  return (
    <div className="tw-ask">
      <Lead more={[why, doubt(m)].filter(Boolean).join(" ")}>{`${claim(m, site.layout.stations)} Is that right?`}</Lead>
      {!locked && (
        <>
          <div className="tw-row two">
            <button type="button" className="tw-btn" onClick={() => void app.answer(m.id, null)}>
              Looks right
            </button>
            {real !== undefined && (
              <button type="button" className="tw-btn tape" onClick={() => void app.answer(m.id, real)} data-testid="read-tape" title="A made-up factory has a made-up tape">
                <Icon name="sizes" />
                Pretend tape
              </button>
            )}
            {onSkip && (
              <button type="button" className="tw-btn quiet" onClick={onSkip}>
                Skip
              </button>
            )}
          </div>
          <form
            className="tw-measure"
            onSubmit={(e) => {
              e.preventDefault();
              use();
            }}
          >
            <label htmlFor="tw-metres">Or I measured it:</label>
            <span className={bad ? "bad" : ""}>
              <input
                id="tw-metres"
                ref={field}
                inputMode="decimal"
                autoComplete="off"
                placeholder={metres(m.value_m).replace(/\s.*/, "")}
                value={text}
                aria-invalid={bad}
                aria-describedby={bad ? "tw-metres-bad" : undefined}
                onChange={(e) => {
                  setText(e.target.value);
                  setBad(false);
                }}
              />
              <i>m</i>
            </span>
            <button type="submit" className="tw-btn tape">
              Use it
            </button>
          </form>
          {bad && (
            <p id="tw-metres-bad" className="tw-bad" role="alert">
              Type a length in metres, such as 2.4. You can also write 240 cm or 8 ft.
            </p>
          )}
        </>
      )}
    </div>
  );
}

function Answers({ app, s }: { app: App; s: AppState }) {
  const done = (s.site?.measurements ?? []).filter((m) => (m.status.state === "corrected" || m.status.state === "confirmed") && m.kind !== "reference");
  if (done.length === 0) return null;
  return (
    <Fold title={`Your ${plural(done.length, "answer")}`}>
      <ul className="tw-list">
        {done.map((m) => (
          <li key={m.id}>
            <button type="button" className="tw-line" onClick={() => app.look(m.id)}>
              <span>{m.label}</span>
              <b>{metres(m.value_m)}</b>
            </button>
            <button type="button" className="tw-icon" aria-label={`Take back: ${m.label}`} onClick={() => void app.takeBack(m.id)}>
              <Icon name="undo" size={20} />
            </button>
          </li>
        ))}
      </ul>
    </Fold>
  );
}

const SIDES: Partial<Record<MeasureKind, string>> = { station_length: "Long", station_width: "Deep", station_height: "High" };

/** Everything about one machine that was tapped. */
function Thing({ app, s }: { app: App; s: AppState }) {
  const site = s.site;
  const station = site?.layout.stations.find((x) => x.id === s.thing);
  if (!station || !site) return null;
  const mine = new Set(site.layout.gaps.filter((g) => g.between.includes(station.id)).map((g) => g.id));
  const sizes = site.measurements.filter((m) => m.subject === station.id || (m.kind === "gap_width" && mine.has(m.subject)));
  const m = findSize(site, s.size);
  return (
    <>
      <button type="button" className="tw-back" onClick={() => app.pickThing(null)}>
        <Icon name="back" size={18} />
        Back to the questions
      </button>
      <h3>{station.label}</h3>
      <div className="tw-chips" role="group" aria-label="Sizes">
        {sizes.map((x) => (
          <button type="button" key={x.id} aria-pressed={x.id === s.size} onClick={() => app.look(x.id)}>
            <small>{SIDES[x.kind] ?? gapTo(site.layout.gaps.find((g) => g.id === x.subject), station.id, site.layout.stations)}</small>
            {metres(x.value_m)}
          </button>
        ))}
      </div>
      {m && <Ask app={app} s={s} m={m} why={null} />}
    </>
  );
}

export function SizesStep({ app, s }: { app: App; s: AppState }) {
  const site = s.site;
  if (!site) return null;
  if (s.thing) return <Thing app={app} s={s} />;
  const open = openQuestions(s);
  const q = [...floorChecks(site), ...site.questions].find((x) => x.measurement_id === s.size) ?? null;
  const m = findSize(site, s.size);
  const sized = site.sizes_confirmed;
  const scale = open.filter(isScale);
  const gaps = open.filter((x) => !isScale(x));
  const problems = site.blockers.filter((b) => !(sized || (q && /measure .* more with a tape/i.test(b))));
  const own = !s.demo;
  const move = own && site.brief.jobs.length === 0 ? (
    <button type="button" className="tw-btn go" onClick={() => app.describeWork(true)} data-testid="to-work">
      Next: the work
    </button>
  ) : (
    <button type="button" className="tw-btn go" onClick={() => void app.go("robots")} disabled={!app.can("robots")} data-testid="to-robots">
      Choose robots
    </button>
  );
  return (
    <>
      {problems.map((b) => (
        <p key={b} className="tw-bad" role="alert">
          {b}
        </p>
      ))}
      {!sized && fromPhoto(site) && site.measurements.some((m) => m.status.state === "corrected" && m.kind !== "reference") && (
        <div className="tw-row">
          <span className="tw-soft">Two tape lengths don&apos;t agree. Did you type both sides of the taped rectangle right?</span>
          <button type="button" className="tw-btn small" onClick={() => app.markPhoto(true)}>
            Back to the photo
          </button>
        </div>
      )}
      {!sized && q && <p className="tw-count">{!isScale(q) ? "Check one size with a tape, so that I know my sizes are true:" : scale.length > 1 ? "I need two sizes from a tape. First:" : "One more from the tape:"}</p>}
      {sized && q?.why === FLOOR_CHECK && <p className="tw-count">Now check one length along the floor:</p>}
      {sized && gaps.length > 0 && q && q.why !== FLOOR_CHECK && <p className="tw-count">The model has its true size. {gaps.length === 1 ? "One more size decides" : "These sizes decide"} which robots fit:</p>}
      {m && (q || !sized) ? (
        <Ask app={app} s={s} m={m} why={q ? whyAsk(q) : null} onSkip={sized ? () => app.skip(m.id) : undefined} />
      ) : m ? (
        <Ask app={app} s={s} m={m} why={null} />
      ) : (
        sized && <Lead more="Sizes that you didn't measure are not trusted. There, robots plan with the safe, smaller value.">All set. The sizes are good enough to choose robots.</Lead>
      )}
      {sized && (
        <div className="tw-row end">
          {move}
          {own && site.brief.jobs.length > 0 && (
            <button type="button" className="tw-btn" onClick={() => app.describeWork(true)}>
              Change the work
            </button>
          )}
          {gaps.length > 0 && <span className="tw-soft">You can skip the rest. Then robots plan with the safe, smaller value.</span>}
        </div>
      )}
      <Answers app={app} s={s} />
      <p className="tw-soft">Tap a machine or a yellow tag to check any other size.</p>
    </>
  );
}
