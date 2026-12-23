"use client";

import dynamic from "next/dynamic";
import { useEffect, useState } from "react";
import { type Engine, pickEngine } from "../engine";
import "../twin.css";

// The scene needs a canvas, so nothing of it is drawn on the server.
const TwinApp = dynamic(() => import("./TwinApp").then((m) => m.TwinApp), { ssr: false });

const NOTE = "The server has no factory twin right now, so this page works everything out on your own device. What you do here stays here.";

/** The twin inside the dashboard, below its header. */
export default function TwinPage() {
  const [engine, setEngine] = useState<Engine | null>(null);
  useEffect(() => {
    let live = true;
    void pickEngine("/twin/engine.js").then((e) => (live ? setEngine(e) : e.dispose()));
    return () => {
      live = false;
    };
  }, []);
  return (
    <div className="tw-page" data-testid="twin-page">
      {engine ? <TwinApp engine={engine} theme="dark" note={engine.kind === "browser" ? NOTE : undefined} /> : <p role="status">Factory twin. The model is on its way.</p>}
    </div>
  );
}
