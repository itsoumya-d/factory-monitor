"use client";

import { useEffect, useMemo, useRef, useState } from "react";
import { useStore } from "zustand";
import type { App, AppState } from "../app";
import { MOST_ROUNDS, type Writer } from "../claude";
import { clock, duration, metres, percent, plural, times } from "../format";
import { CLIP_S, mainFindings, type Player, SPEEDS } from "../player";
import { placeNames, planChanges, planWords } from "../program";
import type { TwinState } from "../types";
import { Copy, Fold, Icon, Lead } from "./bits";

const goodsName = (site: TwinState) => (site.brief.jobs.some((j) => j.kind.kind === "palletise" && /case/i.test(j.label)) ? "cases" : "boxes");

export function RunStep({ app, s, writer }: { app: App; s: AppState; writer: Writer | null | undefined }) {
  if (!s.site || !s.player) return <Lead>The robots get ready.</Lead>;
  return <Shift app={app} s={s} site={s.site} player={s.player} writer={writer} />;
}

function Shift({ app, s, site, player, writer }: { app: App; s: AppState; site: TwinState; player: Player; writer: Writer | null | undefined }) {
  const p = useStore(player.store);
  const goods = goodsName(site);
  const stacks = site.brief.jobs.some((j) => j.kind.kind === "palletise" && site.proposal?.assignments.find((a) => a.job_id === j.id)?.units);
  if (!p.ready && !p.error) return <Lead more="I work out the first quarter of an hour.">The robots get ready.</Lead>;
  const quarter = p.clip * CLIP_S;
  const quarters = Math.ceil(player.end / CLIP_S);
  return (
    <>
      {p.error && (
        <p className="tw-bad" role="alert">
          {p.error}
        </p>
      )}
      <div className="tw-play">
        <button type="button" className="tw-big" onClick={() => player.play(!p.playing)} aria-label={p.playing ? "Pause" : "Play"} data-testid="play">
          <Icon name={p.playing ? "pause" : "run"} size={28} />
        </button>
        <div className="tw-time">
          <b data-testid="clock">{clock(p.t)}</b>
          <small>{p.waiting ? "Working out the next part" : `into a shift of ${duration(player.hours * 60)}`}</small>
        </div>
        <div className="tw-speeds" role="group" aria-label="Speed">
          {SPEEDS.map((v) => (
            <button type="button" key={v} aria-pressed={p.speed === v} onClick={() => player.speed(v)}>
              {v}x
            </button>
          ))}
        </div>
      </div>
      <div className="tw-scrub">
        <button type="button" className="tw-icon" aria-label="15 minutes back" disabled={p.clip === 0} onClick={() => player.seek((p.clip - 1) * CLIP_S)}>
          <Icon name="back" size={20} />
        </button>
        <input
          type="range"
          aria-label="Time in this quarter of an hour"
          aria-valuetext={clock(p.t)}
          min={0}
          max={CLIP_S - 1}
          step={1}
          value={Math.min(CLIP_S - 1, Math.max(0, p.t - quarter))}
          onChange={(e) => player.seek(quarter + Number(e.target.value))}
        />
        <button type="button" className="tw-icon" aria-label="15 minutes on" disabled={p.clip >= quarters - 1} onClick={() => player.seek((p.clip + 1) * CLIP_S)}>
          <Icon name="next" size={20} />
        </button>
      </div>
      <p className="tw-soft">Tap a robot to go along with it.</p>
      <dl className="tw-counts">
        {stacks && (
          <div>
            <dd data-testid="stacked">{p.stacked}</dd>
            <dt>{goods} stacked</dt>
          </div>
        )}
        {stacks && (
          <div className={p.queued > 12 ? "warn" : ""}>
            <dd>{p.queued}</dd>
            <dt>{goods} waiting</dt>
          </div>
        )}
        <div>
          <dd>{p.stops}</dd>
          <dt>{p.stops === 1 ? "stop" : "stops"} for people</dt>
        </div>
        <div>
          <dd>{p.closest === null ? "–" : metres(p.closest)}</dd>
          <dt>closest to a person</dt>
        </div>
      </dl>
      <Result app={app} site={site} player={player} goods={goods} />
      <Tell app={app} s={s} site={site} player={player} writer={writer} />
      <Programs app={app} site={site} player={player} />
    </>
  );
}

function Result({ site, player, goods }: { app: App; site: TwinState; player: Player; goods: string }) {
  const p = useStore(player.store);
  const h = duration(player.hours * 60);
  const limits = (
    <Fold title="What this test can't tell you">
      <ul className="tw-dots">
        {p.limits.map((l) => (
          <li key={l}>{l}</li>
        ))}
      </ul>
    </Fold>
  );
  if (!p.shift) {
    const secs = Math.round((p.msPerHour * player.hours) / 1000);
    return (
      <>
        <h3>The whole shift</h3>
        {p.shiftBusy ? (
          <p role="status">I play all {h} through at once. {secs > 5 ? `That takes about ${duration(secs / 60)}.` : ""}</p>
        ) : (
          <button type="button" className="tw-btn wide" onClick={() => void player.shift()}>
            Play all {h} at once{secs > 5 ? `, about ${secs < 60 ? `${secs} seconds` : duration(secs / 60)}` : ""}
          </button>
        )}
        {limits}
      </>
    );
  }
  const r = p.shift;
  const good = r.collisions === 0 && r.kept_up;
  const facts = [
    ...(r.items_stacked > 0 ? [`${r.items_stacked.toLocaleString("en-IN")} ${goods} stacked, ${plural(r.pallets_finished, "full pallet")}.`] : []),
    `${plural(r.trips_done, "trip")} with a load.`,
    r.collisions === 0 ? "Robots touched nobody and nothing." : `Robots touched something ${times(r.collisions)}. That must never happen.`,
    `They stopped for people ${times(r.protective_stops)}.`,
    ...(r.lowest_battery !== null ? [`The lowest battery was at ${percent(r.lowest_battery)}.`] : []),
  ];
  const findings = mainFindings(r);
  return (
    <>
      <div className={`tw-result ${good ? "good" : "poor"}`} data-testid="shift-result">
        <Lead>{good ? `They kept up for all ${h}.` : r.collisions > 0 ? "This is not safe yet." : `They did not keep up for all ${h}.`}</Lead>
        <ul className="tw-dots">
          {facts.map((f) => (
            <li key={f}>{f}</li>
          ))}
        </ul>
      </div>
      {findings.length > 0 && (
        <Fold title={`${plural(findings.length, "thing")} to know`} open={!good}>
          <ul className="tw-dots">
            {findings.map((f) => (
              <li key={f.message} className={f.severity}>
                {f.message}
              </li>
            ))}
          </ul>
        </Fold>
      )}
      {limits}
      {r.utilisation.length > 0 && <Busy site={site} player={player} />}
    </>
  );
}

function Busy({ player }: { site: TwinState; player: Player }) {
  const shift = useStore(player.store, (p) => p.shift);
  const cast = player.robots;
  if (!shift || !cast) return null;
  const names = [...cast.mobiles.map((m) => m.name), ...cast.arms.map((a) => a.name)];
  return (
    <Fold title="How busy each robot was">
      <ul className="tw-busy">
        {names.map((n, i) => (
          <li key={i}>
            <span>
              {n} <b>{percent(shift.utilisation[i] ?? 0)}</b>
            </span>
            <div className="tw-fit-bar" aria-hidden="true">
              <i style={{ width: `${Math.min(100, 100 * (shift.utilisation[i] ?? 0))}%` }} />
            </div>
          </li>
        ))}
      </ul>
    </Fold>
  );
}

const FORMATS = [
  { id: "vda5050", name: "Robot fleet (VDA 5050)", for: "mobile" },
  { id: "nav2", name: "ROS robots (Nav2)", for: "mobile" },
  { id: "urscript", name: "Arm (URScript)", for: "arm" },
  { id: "urdf", name: "3D drawing (URDF)", for: "own" },
] as const;

function Programs({ app, site, player }: { app: App; site: TwinState; player: Player }) {
  const plans = useStore(player.store, (p) => p.plans);
  const names = useMemo(() => placeNames(site.layout), [site.layout]);
  const [file, setFile] = useState<{ key: string; name: string; text: string } | null>(null);
  const label = (id: string) => site.brief.jobs.find((j) => j.id === id)?.label ?? id;
  return (
    <Fold title="The program of each robot">
      <p className="tw-soft">These are drafts. A trained person must check them and try them slowly before a robot moves.</p>
      {plans.map((plan) => {
        const mobile = plan.steps.some((x) => x.do === "go_to");
        const own = site.proposal?.assignments.find((a) => a.job_id === plan.job_id)?.concept;
        return (
          <div key={plan.id} className="tw-program">
            <h4>{label(plan.job_id)}</h4>
            <ol>
              {planWords(plan, names).map((w, i) => (
                <li key={i}>{w}</li>
              ))}
            </ol>
            <div className="tw-row">
              {FORMATS.filter((f) => (f.for === "own" ? !!own : f.for === (mobile ? "mobile" : "arm"))).map((f) => (
                <button
                  type="button"
                  key={f.id}
                  className="tw-btn small"
                  onClick={async () => setFile({ key: plan.id, name: f.name, text: await app.export(plan.job_id, f.id) })}
                >
                  {f.name}
                </button>
              ))}
            </div>
            {file?.key === plan.id && (
              <div className="tw-file">
                <div>
                  <b>{file.name}</b>
                  <Copy text={file.text} />
                </div>
                <pre tabIndex={0}>{file.text}</pre>
              </div>
            )}
          </div>
        );
      })}
    </Fold>
  );
}

const TROUBLE: Record<string, string> = {
  busy: "Claude has too many requests right now. Please try again in a few minutes.",
  stopped: "Stopped. The old program is still in use.",
  failed: "Claude did not answer. Please try again.",
};

const MCP = "claude mcp add shado-twin -- shado-twin mcp --site site.json";

/** "Tell Claude what to change". */
function Tell({ app, s, site, player, writer }: { app: App; s: AppState; site: TwinState; player: Player; writer: Writer | null | undefined }) {
  const plans = useStore(player.store, (p) => p.plans);
  const [job, setJob] = useState("");
  const [wish, setWish] = useState("");
  const [gone, setGone] = useState(false);
  const names = useMemo(() => placeNames(site.layout), [site.layout]);
  const chat = s.chat;
  useEffect(() => {
    if (chat?.trouble === "gone") setGone(true);
  }, [chat?.trouble]);
  // The newest line is the first one, and it stays in sight on a phone.
  const news = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (chat?.running || chat?.done) news.current?.firstElementChild?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }, [chat?.running, chat?.done, chat?.writing, chat?.rounds.length]);
  const label = (id: string) => site.brief.jobs.find((j) => j.id === id)?.label ?? id;
  const on = job || plans[0]?.job_id || "";
  if (writer === undefined) return null;
  if (!writer || gone) {
    return (
      <Fold title="Let Claude write the programs">
        <p>Connect Claude Code to this factory once. Then tell Claude what to change, in your own words. Every program is checked here before it counts.</p>
        <div className="tw-file">
          <div>
            <b>Type this in a terminal</b>
            <Copy text={MCP} />
          </div>
          <pre tabIndex={0}>{MCP}</pre>
        </div>
      </Fold>
    );
  }
  return (
    <section className="tw-tell">
      <h3>Tell Claude what to change</h3>
      <label htmlFor="tw-job">For which job?</label>
      <select id="tw-job" value={on} onChange={(e) => setJob(e.target.value)} disabled={chat?.running}>
        {plans.map((p) => (
          <option key={p.job_id} value={p.job_id}>
            {label(p.job_id)}
          </option>
        ))}
      </select>
      <label htmlFor="tw-wish">What should be different?</label>
      <textarea id="tw-wish" rows={2} placeholder="Drive slower near the people" value={wish} onChange={(e) => setWish(e.target.value)} disabled={chat?.running} />
      <div className="tw-row">
        {chat?.running ? (
          <button type="button" className="tw-btn" onClick={() => app.stop()}>
            Stop
          </button>
        ) : (
          <button type="button" className="tw-btn go" disabled={!wish.trim() || !on} onClick={() => void app.tell(writer, on, wish)} data-testid="tell">
            Ask Claude
          </button>
        )}
      </div>
      {chat && (
        <div className="tw-rounds" aria-live="polite" ref={news}>
          {chat.running && <p role="status">{chat.writing > 0 ? (chat.writing === 1 ? "Claude writes a program." : `Claude puts it right. Try ${chat.writing} of ${MOST_ROUNDS}.`) : "The check plays a whole shift with it."}</p>}
          {!chat.running && chat.done === false && !chat.trouble && <p>Claude found no program that passes. The old one is still in use.</p>}
          {chat.trouble && TROUBLE[chat.trouble] && <p role="alert">{TROUBLE[chat.trouble]}</p>}
          {chat.rounds
            .map((r, i) => (
              <div key={i} className={r.accepted ? "good" : "poor"}>
                <b>{r.accepted ? "It passed. The robots use it now." : `Try ${i + 1} did not pass.`}</b>
                {r.plan && (
                  <ul className="tw-dots">
                    {planChanges(chat.before, r.plan, names).map((c) => (
                      <li key={c}>{c}</li>
                    ))}
                  </ul>
                )}
                {!r.accepted &&
                  r.findings
                    .filter((f) => f.severity === "error" || f.code === "run_too_short")
                    .slice(0, 3)
                    .map((f) => <p key={f.message}>The check says: {f.message}</p>)}
              </div>
            ))
            .reverse()}
        </div>
      )}
    </section>
  );
}
