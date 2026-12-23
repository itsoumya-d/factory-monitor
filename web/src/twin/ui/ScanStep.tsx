"use client";

import { type App, type AppState, fromPhoto } from "../app";
import { DEMOS, type Demo } from "../demos";
import { percent } from "../format";
import { foundWords } from "../words";
import { Icon, Lead } from "./bits";

function Plan({ demo }: { demo: Demo }) {
  const [w, h] = demo.hall;
  const pad = w * 0.03;
  return (
    <svg className="tw-plan" viewBox={`${-pad} ${-pad} ${w + 2 * pad} ${h + 2 * pad}`} aria-hidden="true">
      <rect x="0" y="0" width={w} height={h} className="floor" strokeWidth={w * 0.018} />
      {demo.plan.map(([, , kind, x0, y0, x1, y1], i) =>
        kind === "tank" ? (
          <circle key={i} cx={(x0 + x1) / 2} cy={h - (y0 + y1) / 2} r={(x1 - x0) / 2} className="thing" />
        ) : (
          <rect key={i} x={x0} y={h - y1} width={x1 - x0} height={y1 - y0} rx={w * 0.006} className="thing" />
        ),
      )}
    </svg>
  );
}

export function ScanStep({ app, s }: { app: App; s: AppState }) {
  if (s.arriving) return <Lead more="Every dot is a spot that a camera measured. Now the machines take shape.">This is what the cameras saw.</Lead>;
  if (s.site) {
    const unseen = s.site.layout.unknown_share;
    const photo = fromPhoto(s.site);
    return (
      <>
        <Lead more={photo ? "This is the piece of floor that you marked." : s.site.sizes_confirmed ? null : "No tape has touched it yet, so the whole model may be too large or too small."}>{foundWords(s.site)}</Lead>
        {unseen > 0.001 && <p className="tw-soft">{unseen < 0.01 ? "Less than 1 %" : percent(unseen)} of the floor {photo ? "is not marked as clear" : "was hidden from the cameras"}. It is hatched, and no robot is ever sent there.</p>}
        <div className="tw-row">
          <button type="button" className="tw-btn go" onClick={() => void app.go("sizes")}>
            Check the sizes
          </button>
          {photo && (
            <button type="button" className="tw-btn" onClick={() => app.markPhoto(true)}>
              Change the marks
            </button>
          )}
          <button type="button" className="tw-btn" onClick={() => app.startOver()}>
            Another factory
          </button>
        </div>
      </>
    );
  }
  return (
    <>
      <Lead more="Cameras scan the floor. You check the sizes. Then I choose robots, and you watch them work.">Pick a factory to try it on.</Lead>
      <div className="tw-demos">
        {DEMOS.map((d) => (
          <button type="button" key={d.id} className="tw-demo" onClick={() => void app.startDemo(d.id)} data-testid={`demo-${d.id}`}>
            <Plan demo={d} />
            <span>
              <b>{d.name}</b>
              <small>{d.line}</small>
            </span>
          </button>
        ))}
      </div>
      <button type="button" className="tw-btn wide" onClick={() => app.markPhoto(true)} data-testid="own-photo">
        <Icon name="photo" />
        My own photo
      </button>
      <p className="tw-soft">The three factories are made up. The scan, the checks and the robots are worked out for real, here on your device.</p>
    </>
  );
}
