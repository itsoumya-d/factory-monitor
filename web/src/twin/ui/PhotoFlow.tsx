"use client";

import { useRef, useState } from "react";
import { useStore } from "zustand";
import type { App } from "../app";
import { addPhoto, addThing, closeClear, type Draft, dropThing, emptyDraft, nextHint, openClear, placeOf, thingDone, toScan } from "../marks";
import type { Sample } from "../sample";
import type { StationKind } from "../types";
import { Fold, Icon, Lead } from "./bits";
import { change, type MarkStore } from "./PhotoStage";

const KINDS: { kind: StationKind; name: string }[] = [
  { kind: "machine", name: "Machine" },
  { kind: "wet_machine", name: "Machine with water" },
  { kind: "conveyor", name: "Conveyor" },
  { kind: "tank", name: "Tank" },
  { kind: "storage", name: "Rack or store" },
  { kind: "pallet_spot", name: "Place for a pallet" },
];

const LARGEST = 1600;

/** Reads a photo and makes it small enough to handle on a phone. It stays in the page. */
async function readPhoto(file: File): Promise<{ url: string; width: number; height: number }> {
  const picture = await createImageBitmap(file);
  const k = Math.min(1, LARGEST / Math.max(picture.width, picture.height));
  const canvas = document.createElement("canvas");
  canvas.width = Math.round(picture.width * k);
  canvas.height = Math.round(picture.height * k);
  canvas.getContext("2d")?.drawImage(picture, 0, 0, canvas.width, canvas.height);
  picture.close();
  return { url: canvas.toDataURL("image/jpeg", 0.9), width: canvas.width, height: canvas.height };
}

export function PhotoFlow({ app, store, sample }: { app: App; store: MarkStore; sample: () => Sample | null }) {
  const { draft, past } = useStore(store);
  const [trouble, setTrouble] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [kind, setKind] = useState<StationKind>("machine");
  const [help, setHelp] = useState<Sample | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const p = draft.photos[draft.at];
  const set = (f: (d: Draft) => Draft) => {
    setTrouble(null);
    change(store, f);
  };
  const back = () => {
    setTrouble(null);
    store.setState((s) => (s.past.length ? { draft: s.past[s.past.length - 1], past: s.past.slice(0, -1) } : s));
  };
  const leave = () => {
    store.setState({ draft: emptyDraft, past: [] });
    app.markPhoto(false);
  };
  const choose = async (file: File | undefined) => {
    if (!file) return;
    try {
      const photo = await readPhoto(file);
      setHelp(null);
      set((d) => addPhoto(d, photo));
    } catch {
      setTrouble("I can't read this file. Please choose a photo, such as a JPG.");
    }
  };
  const measure = async () => {
    const r = toScan(draft, "My factory");
    if ("missing" in r) {
      setTrouble(r.missing);
      set((d) => ({ ...d, stage: r.stage, thing: null }));
      setTrouble(r.missing);
      return;
    }
    const why = await app.startPhotos(r.scan, help?.tape ?? {});
    if (why) {
      store.setState((s) => ({ ...s, draft: { ...s.draft, ...placeOf(why, s.draft) } }));
      setTrouble(why);
    }
  };
  const picker = (
    <input ref={input} type="file" accept="image/*" hidden onChange={(e) => (void choose(e.target.files?.[0]), (e.target.value = ""))} data-testid="photo-file" />
  );

  if (!p) {
    return (
      <>
        <button type="button" className="tw-back" onClick={leave}>
          <Icon name="back" size={18} />
          The made-up factories
        </button>
        <Lead more="The photo never leaves this device.">Take a photo from high up.</Lead>
        <ol className="tw-advice">
          <li>Stick a rectangle on the floor with tape, about 2 metres by 1.5 metres. Measure both sides.</li>
          <li>Stand on a firm ladder, so that the camera is about 2.2 metres up. Let somebody hold the ladder.</li>
          <li>Show one aisle, with the whole rectangle in the picture. A bigger hall takes more photos.</li>
        </ol>
        {trouble && (
          <p className="tw-bad" role="alert">
            {trouble}
          </p>
        )}
        {picker}
        <div className="tw-row">
          <button type="button" className="tw-btn go" onClick={() => input.current?.click()}>
            <Icon name="photo" />
            Choose a photo
          </button>
          <button
            type="button"
            className="tw-btn"
            data-testid="sample-photo"
            onClick={() => {
              const s = sample();
              if (!s) return setTrouble("The sample needs 3D, and this browser can't draw it.");
              setHelp(s);
              set((d) => ({ ...addPhoto(d, s), sides: s.sides }));
            }}
          >
            Try a made-up photo
          </button>
        </div>
      </>
    );
  }

  const show = help && (
    <button type="button" className="tw-btn" onClick={() => set((d) => help.mark(d))} data-testid="show-me">
      Show me how
    </button>
  );
  const undo = (
    <button type="button" className="tw-btn" onClick={back} disabled={past.length === 0}>
      <Icon name="undo" size={20} />
      Undo
    </button>
  );
  const thing = draft.thing === null ? null : p.things[draft.thing];
  return (
    <>
      <div className="tw-tabs" role="group" aria-label="What to mark">
        {(["floor", "clear", "things"] as const).map((id) => (
          <button type="button" key={id} aria-pressed={draft.stage === id} onClick={() => set((d) => ({ ...d, stage: id, thing: null }))}>
            {{ floor: "Tape", clear: "Clear floor", things: "Machines" }[id]}
          </button>
        ))}
      </div>
      {trouble && (
        <p className="tw-bad" role="alert">
          {trouble}
        </p>
      )}
      <Lead more={past.length < 3 ? "Press, slide until the cross is on the spot, and let go. You can move every point later." : null}>{nextHint(draft)}</Lead>
      {draft.stage === "floor" && (
        <>
          {p.rect.length === 4 && (
            <div className="tw-form two">
              {(["A", "B"] as const).map((n, i) => (
                <label key={n} htmlFor={`tw-side-${n}`}>
                  Side {n}, in metres
                  <input
                    id={`tw-side-${n}`}
                    inputMode="decimal"
                    autoComplete="off"
                    value={draft.sides[i]}
                    placeholder={i ? "1.5" : "2.0"}
                    onChange={(e) => {
                      const sides: [string, string] = i ? [draft.sides[0], e.target.value] : [e.target.value, draft.sides[1]];
                      change(store, (d) => ({ ...d, sides }), false);
                    }}
                  />
                </label>
              ))}
            </div>
          )}
          <div className="tw-row">
            {p.rect.length === 4 ? (
              <button type="button" className="tw-btn go" onClick={() => set((d) => ({ ...d, stage: "clear" }))} data-testid="mark-next">
                Next: the clear floor
              </button>
            ) : (
              show
            )}
            {undo}
          </div>
        </>
      )}
      {draft.stage === "clear" && (
        <div className="tw-row">
          {p.closed ? (
            <>
              <button type="button" className="tw-btn go" onClick={() => set((d) => ({ ...d, stage: "things", thing: null }))} data-testid="mark-next">
                Next: the machines
              </button>
              <button type="button" className="tw-btn" onClick={() => set(openClear)}>
                Add corners
              </button>
            </>
          ) : (
            <>
              {p.clear.length >= 3 && (
                <button type="button" className="tw-btn go" onClick={() => set(closeClear)}>
                  Close the outline
                </button>
              )}
              {p.clear.length === 0 && show}
            </>
          )}
          {undo}
        </div>
      )}
      {draft.stage === "things" && thing && !thingDone(thing) && <div className="tw-row">{undo}</div>}
      {draft.stage === "things" && (!thing || thingDone(thing)) && (
        <>
          {p.things.length > 0 && (
            <ul className="tw-list">
              {p.things.map((t, i) => (
                <li key={i}>
                  <button type="button" className="tw-line" onClick={() => set((d) => ({ ...d, thing: i }))}>
                    <span>{t.label}</span>
                    {!thingDone(t) && <small>not finished</small>}
                  </button>
                  <button type="button" className="tw-icon" aria-label={`Remove ${t.label}`} onClick={() => set((d) => dropThing(d, i))}>
                    <Icon name="bin" size={20} />
                  </button>
                </li>
              ))}
            </ul>
          )}
          <form
            className="tw-form"
            onSubmit={(e) => {
              e.preventDefault();
              if (!name.trim()) return setTrouble("Give it a name first, such as Oven 1.");
              set((d) => addThing(d, name, kind));
              setName("");
            }}
          >
            <label htmlFor="tw-thing">
              What is it called?
              <input id="tw-thing" value={name} autoComplete="off" placeholder="Oven 1" onChange={(e) => setName(e.target.value)} />
            </label>
            <div className="tw-chips" role="group" aria-label="What kind of thing it is">
              {KINDS.map((k) => (
                <button type="button" key={k.kind} className="text" aria-pressed={kind === k.kind} onClick={() => setKind(k.kind)}>
                  {k.name}
                </button>
              ))}
            </div>
            <div className="tw-row">
              <button type="submit" className="tw-btn">
                <Icon name="plus" size={20} />
                Mark it
              </button>
              {p.things.length === 0 && show}
              {undo}
            </div>
          </form>
          {p.things.some(thingDone) && (
            <button type="button" className="tw-btn go wide" onClick={() => void measure()} data-testid="measure">
              Measure everything
            </button>
          )}
          <Fold title="More photos of this hall">
            <p>Take each one so that the same taped rectangle is in it. Tap its corners in the same order. Mark every machine in one photo only.</p>
            {picker}
            <div className="tw-row">
              <button type="button" className="tw-btn" onClick={() => input.current?.click()}>
                <Icon name="photo" />
                Add a photo
              </button>
              {draft.photos.length > 1 &&
                draft.photos.map((_, i) => (
                  <button type="button" key={i} className="tw-btn small" aria-pressed={i === draft.at} onClick={() => set((d) => ({ ...d, at: i, thing: null }))}>
                    Photo {i + 1}
                  </button>
                ))}
            </div>
          </Fold>
        </>
      )}
      <button type="button" className="tw-back" onClick={leave}>
        <Icon name="back" size={18} />
        Leave this photo
      </button>
    </>
  );
}
