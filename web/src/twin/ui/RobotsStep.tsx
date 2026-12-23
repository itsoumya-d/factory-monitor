"use client";

import { useMemo, useState } from "react";
import type { App, AppState } from "../app";
import type { Director } from "../scene/director";
import { sliderRange, movingJoints } from "../kinematics";
import { duration, forceAsWeight, kilos, metres, newtons, percent, plural, watts, wattHours } from "../format";
import type { Assignment, Joint, RobotConcept, TwinState } from "../types";
import { classWords, effortWords, mainReason, robotName, shortName } from "../words";
import { Fit, Fold, Icon, Lead, Ring } from "./bits";

/** Which robot does a job now: the program that was kept decides. */
function ownRobot(site: TwinState, a: Assignment): boolean {
  if (!a.concept) return false;
  if (!a.chosen) return true;
  return site.programs.some((p) => p.job_id === a.job_id && p.robot_id === a.concept?.id);
}

function Picture({ director, a, site, own }: { director: Director | null; a: Assignment; site: TwinState; own: boolean }) {
  const src = useMemo(() => director?.picture(a, site.robots, own) ?? null, [director, a, site.robots, own]);
  // eslint-disable-next-line @next/next/no-img-element -- a data URL made from the scene, nothing to optimise
  return src ? <img className="tw-pic" src={src} alt="" /> : <span className="tw-pic" />;
}

export function RobotsStep({ app, s, director }: { app: App; s: AppState; director: Director | null }) {
  const site = s.site;
  const p = site?.proposal;
  if (!site || !p) return null;
  if (s.studio) return <Studio app={app} s={s} director={director} />;
  const a = p.assignments.find((x) => x.job_id === s.job);
  if (a) return <JobView app={app} s={s} site={site} a={a} director={director} />;
  const jobs = p.assignments.filter((x) => x.units > 0);
  const idle = p.assignments.filter((x) => x.units === 0 && x.automatable > 0);
  const label = (id: string) => site.brief.jobs.find((j) => j.id === id)?.label ?? id;
  const machines = new Set(jobs.map((x) => (ownRobot(site, x) ? x.concept?.id : x.chosen))).size;
  return (
    <>
      <div className="tw-share">
        <Ring share={p.automated_share}>{percent(p.automated_share)}</Ring>
        <Lead more="People keep the rest. A factory without any people is not possible today.">{`Robots can take over ${percent(p.automated_share)} of the work you listed.`}</Lead>
      </div>
      <button type="button" className="tw-btn go wide" onClick={() => void app.go("run")} disabled={!s.setup} data-testid="to-run">
        <Icon name="run" />
        Watch them work
      </button>
      <h3>{plural(jobs.length, "job")} for {plural(machines, "kind")} of robot</h3>
      <ul className="tw-jobs">
        {jobs.map((x) => {
          const own = ownRobot(site, x);
          return (
            <li key={x.job_id}>
              <button type="button" onClick={() => app.pickJob(x.job_id)}>
                <Picture director={director} a={x} site={site} own={own} />
                <span>
                  <b>{label(x.job_id)}</b>
                  <small>
                    {own ? "Made for your factory" : robotName(x, site.robots)}
                    {x.units > 1 ? `, ${x.units} of them` : ""}
                  </small>
                </span>
                <Icon name="next" size={18} />
              </button>
            </li>
          );
        })}
      </ul>
      {p.warnings.map((w) => (
        <p key={w} className="tw-note-line">
          {w}
        </p>
      ))}
      <Fold title="What stays with people, and why">
        <ul className="tw-plain">
          {p.stays_human
            .filter((h) => h.labour_min_per_shift >= 1)
            .sort((x, y) => y.labour_min_per_shift - x.labour_min_per_shift)
            .map((h) => (
              <li key={h.label}>
                <b>
                  {h.label} <i>{duration(h.labour_min_per_shift)} a shift</i>
                </b>
                {h.reason}
              </li>
            ))}
        </ul>
      </Fold>
      {idle.length > 0 && (
        <Fold title="Work that needs no robot">
          <ul className="tw-plain">
            {idle.map((x) => (
              <li key={x.job_id}>
                <b>{label(x.job_id)}</b>
                {x.note}
              </li>
            ))}
          </ul>
        </Fold>
      )}
      <Fold title={p.chargers.length ? `${plural(p.chargers.length, "charging station")} and power` : "Charging and power"}>
        <ul className="tw-plain">
          <li>
            <b>Plan for {watts(p.connected_load_w)} of electricity</b>
            That is what all robots and chargers draw together.
          </li>
          {p.chargers.map((c, i) => (
            <li key={c.id}>
              <b>Charging station {i + 1}</b>
              {c.why.join(" ")}
            </li>
          ))}
        </ul>
      </Fold>
    </>
  );
}

function JobView({ app, s, site, a, director }: { app: App; s: AppState; site: TwinState; a: Assignment; director: Director | null }) {
  const [all, setAll] = useState(false);
  const job = site.brief.jobs.find((j) => j.id === a.job_id);
  const own = ownRobot(site, a);
  const spec = site.robots?.find((r) => r.id === a.chosen);
  const chosen = a.candidates.find((c) => c.robot_id === a.chosen);
  const others = a.candidates.filter((c) => c.robot_id !== a.chosen);
  const load = job && "load" in job.kind ? job.kind.load : job && "item" in job.kind ? job.kind.item : null;
  const effort = own ? a.concept?.effort : (a.effort ?? a.concept?.effort);
  const charger = site.proposal?.chargers.findIndex((c) => c.serves.includes(own ? (a.concept?.id ?? "") : (a.chosen ?? ""))) ?? -1;
  const battery = own ? a.concept?.battery_wh : spec?.battery_wh;
  const mobile = !!a.route;
  return (
    <>
      <button type="button" className="tw-back" onClick={() => app.pickJob(null)}>
        <Icon name="back" size={18} />
        All jobs
      </button>
      <Lead more={own ? "A robot drawn for your gaps and heights. Nobody has built it yet." : `${classWords(spec)}. ${spec ? `Made by ${spec.maker}.` : ""}`}>
        {`${job?.label ?? a.job_id}: ${own ? "a robot made for your factory" : robotName(a, site.robots)}${a.units > 1 ? `, ${a.units} of them` : ""}.`}
      </Lead>
      <Picture director={director} a={a} site={site} own={own} />
      <dl className="tw-facts">
        {load && (
          <div>
            <dt>It carries</dt>
            <dd>{kilos(load.mass_kg)}</dd>
            <dd>{load.size_m.map((v) => Math.round(v * 100)).join(" x ")} cm</dd>
          </div>
        )}
        {effort &&
          effortWords(effort).map((e) => (
            <div key={e.name}>
              <dt>{e.name}</dt>
              <dd>{e.value}</dd>
              <dd>{e.plain}</dd>
            </div>
          ))}
        {battery ? (
          <div>
            <dt>Battery</dt>
            <dd>{wattHours(battery)}</dd>
            <dd>{charger >= 0 ? `Charges at station ${charger + 1}` : "No place to charge yet"}</dd>
          </div>
        ) : null}
        {a.route && (
          <div>
            <dt>The way</dt>
            <dd>{metres(a.route.length_m)}</dd>
            <dd>{metres(a.route.min_width_m)} wide at the narrowest</dd>
          </div>
        )}
      </dl>
      {a.concept && (
        <div className="tw-own">
          <Picture director={director} a={a} site={site} own />
          <div>
            <b>{own ? "This is your own robot" : "Or one made for your factory"}</b>
            <small>
              {a.concept.mobile
                ? `${metres(a.concept.envelope_m[1])} wide, for your narrowest gap.`
                : `Reaches ${metres(a.concept.reach_m)}, and works up to ${metres(a.concept.height_range_m[1])} high.`}
            </small>
          </div>
          <div className="tw-row">
            <button type="button" className="tw-btn" onClick={() => app.openStudio(a.job_id)} data-testid="open-studio">
              See it up close
            </button>
            {a.chosen && (
              <button type="button" className="tw-btn" onClick={() => void app.useOwn(a.job_id, !own)} data-testid="use-own">
                {own ? `Use the ${robotName(a, site.robots)} again` : "Let this one do the job"}
              </button>
            )}
          </div>
        </div>
      )}
      {chosen && (
        <Fold title={`Why the ${robotName(a, site.robots)} fits`} open>
          {(all ? chosen.checks : chosen.checks.slice(0, 4)).map((c) => (
            <Fit key={c.name} check={c} />
          ))}
          {chosen.checks.length > 4 && !all && (
            <button type="button" className="tw-btn small" onClick={() => setAll(true)}>
              {plural(chosen.checks.length - 4, "more check")}
            </button>
          )}
        </Fold>
      )}
      {others.length > 0 && (
        <Fold title={chosen ? "Why not another one" : "Why none from a shop fits"} open={!chosen}>
          <ul className="tw-others">
            {others.map((c) => {
              const why = c.verdict === "pass" ? null : mainReason(c);
              const r = site.robots?.find((x) => x.id === c.robot_id);
              return (
                <li key={c.robot_id}>
                  <b>{r ? shortName(r) : c.name}</b>
                  {why ? <Fit check={why} /> : <small>It would do the job too{c.units && c.units > 1 ? `, with ${c.units} of them` : ""}.</small>}
                </li>
              );
            })}
          </ul>
        </Fold>
      )}
      <Fold title={own || !spec ? "What to know first" : "Before you buy one"}>
        <ul className="tw-dots">
          {a.note
            .split(/(?<=[a-z%)]\.) (?=[A-Z])/)
            .filter((x) => x)
            .map((x) => (
              <li key={x}>{x}</li>
            ))}
        </ul>
      </Fold>
      {mobile && s.job && <p className="tw-soft">The yellow tape shows the narrowest place on its way.</p>}
    </>
  );
}

const JOINTS: Record<string, string> = {
  lift: "Up and down",
  shoulder: "Shoulder",
  elbow: "Elbow",
  wrist: "Hand",
  deck_lift: "Lift the deck",
  left_wheel_axle: "Left wheel",
  right_wheel_axle: "Right wheel",
};

function Slider({ joint, value, onChange }: { joint: Joint; value: number; onChange: (v: number) => void }) {
  const [lo, hi] = sliderRange(joint);
  const words = joint.kind === "prismatic" ? `${Math.round((value - Math.min(lo, 0)) * 100)} cm` : `${Math.round((value * 180) / Math.PI)}°`;
  return (
    <label className="tw-slider">
      <span>
        {JOINTS[joint.name] ?? joint.name.replace(/_/g, " ")}
        <b>{words}</b>
      </span>
      <input type="range" min={lo} max={hi} step={(hi - lo) / 200} value={value} onChange={(e) => onChange(Number(e.target.value))} aria-valuetext={words} />
      <small>
        {watts(joint.motor_w)} motor,{" "}
        {joint.kind === "prismatic"
          ? `pushes with ${newtons(joint.effort)}, like holding up ${forceAsWeight(joint.effort)}`
          : `turns with ${joint.effort < 10 ? joint.effort.toFixed(1) : Math.round(joint.effort)} N·m, like ${forceAsWeight(joint.effort)} on a 1 m bar`}
      </small>
    </label>
  );
}

function Studio({ app, s, director }: { app: App; s: AppState; director: Director | null }) {
  const c = s.site?.proposal?.assignments.find((a) => a.job_id === s.studio)?.concept ?? null;
  const [, again] = useState(0);
  if (!c) return null;
  const q = director?.studio?.values ?? [];
  const move = (i: number, v: number) => {
    director?.studio?.joint(i, v);
    again((n) => n + 1);
  };
  return (
    <>
      <button type="button" className="tw-back" onClick={() => app.openStudio(null)}>
        <Icon name="back" size={18} />
        Back to the job
      </button>
      <Lead more="This is an idea for an engineer to start from. Nobody has built or tested it.">{headline(c)}</Lead>
      <h3>Move it</h3>
      {movingJoints(c).map((j, i) => (
        <Slider key={j.name} joint={j} value={q[i] ?? 0} onChange={(v) => move(i, v)} />
      ))}
      <dl className="tw-facts">
        <div>
          <dt>Lifts</dt>
          <dd>{kilos(c.payload_kg)}</dd>
          <dd>That is one load</dd>
        </div>
        {effortWords(c.effort).map((e) => (
          <div key={e.name}>
            <dt>{e.name}</dt>
            <dd>{e.value}</dd>
            <dd>{e.plain}</dd>
          </div>
        ))}
        {c.battery_wh && (
          <div>
            <dt>Battery</dt>
            <dd>{wattHours(c.battery_wh)}</dd>
            <dd>Enough for one shift</dd>
          </div>
        )}
      </dl>
      <Fold title="How each part was chosen">
        <ul className="tw-plain">
          {c.reasons.map((r) => {
            const [head, rest] = r.includes(": ") ? [r.slice(0, r.indexOf(": ")), r.slice(r.indexOf(": ") + 2)] : ["", r];
            return (
              <li key={r}>
                {head && <b>{head}</b>}
                {rest}
              </li>
            );
          })}
        </ul>
      </Fold>
    </>
  );
}

function headline(c: RobotConcept): string {
  return c.mobile
    ? `A cart for your factory. It is ${metres(c.envelope_m[1])} wide and carries ${kilos(c.payload_kg)}.`
    : `An arm for your factory. It reaches ${metres(c.reach_m)} and lifts ${kilos(c.payload_kg)}.`;
}
