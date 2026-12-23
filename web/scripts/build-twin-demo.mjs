#!/usr/bin/env node
/**
 * Builds the factory twin as one page that needs no server.
 *
 *   node scripts/build-twin-demo.mjs            engine and page, into dist-twin/
 *   node scripts/build-twin-demo.mjs --page     only the page, with the engine built before
 *   node scripts/build-twin-demo.mjs --engine   only the engine
 *
 * The engine also goes to public/twin/engine.js, where the dashboard's /twin page looks
 * for it when the API server has no twin.
 *
 * Needs cargo with the target wasm32-unknown-unknown, and wasm-bindgen (or WASM_BINDGEN)
 * in the version that Cargo.lock names. CARGO_TARGET_DIR is respected.
 */
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import react from "@vitejs/plugin-react";
import { build } from "vite";

const web = join(dirname(fileURLToPath(import.meta.url)), "..");
const repo = join(web, "..");
const out = join(web, "dist-twin");
const only = process.argv[2];

function engine() {
  const target = process.env.CARGO_TARGET_DIR ?? join(repo, "target");
  execFileSync("cargo", ["build", "--release", "--locked", "-p", "twin-wasm", "--target", "wasm32-unknown-unknown"], {
    cwd: repo,
    stdio: "inherit",
    env: {
      ...process.env,
      CARGO_TARGET_DIR: target,
      // A small file matters on a phone: about a quarter smaller this way.
      CARGO_PROFILE_RELEASE_LTO: "fat",
      CARGO_PROFILE_RELEASE_CODEGEN_UNITS: "1",
      CARGO_PROFILE_RELEASE_PANIC: "abort",
      CARGO_PROFILE_RELEASE_STRIP: "true",
    },
  });
  const tmp = mkdtempSync(join(tmpdir(), "twin-"));
  try {
    const wasm = join(target, "wasm32-unknown-unknown/release/twin_wasm.wasm");
    execFileSync(process.env.WASM_BINDGEN ?? "wasm-bindgen", ["--target", "no-modules", "--no-typescript", "--out-dir", tmp, wasm], { stdio: "inherit" });
    const glue = readFileSync(join(tmp, "twin_wasm.js"), "utf8");
    const bytes = readFileSync(join(tmp, "twin_wasm_bg.wasm")).toString("base64");
    // As text in a script, because some hosts serve no .wasm files.
    const file = `window.__SHADO_TWIN__=${JSON.stringify({ glue, wasm: bytes })};\n`;
    const served = join(web, "public/twin");
    mkdirSync(served, { recursive: true });
    mkdirSync(out, { recursive: true });
    writeFileSync(join(served, "engine.js"), file);
    writeFileSync(join(out, "engine.js"), file);
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
}

const HTML = `<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Factory twin</title>
<meta name="claude:search" content="A scale model of a factory on a green cutting mat, in 3D. You pick a made-up factory or your own photo, check the sizes with a tape measure, see which robots fit through the gaps, and watch them work a simulated shift. It is a factory layout planner and robot simulator in the browser.">
<meta name="viewport" content="width=device-width, initial-scale=1">
<link rel="stylesheet" href="./app.css">
<style>html,body{height:100%;margin:0;background:#1f6d57}#app{position:fixed;inset:0}#first{position:fixed;inset:0;display:grid;place-content:center;color:#fff;font:500 20px/1.4 system-ui,sans-serif;text-align:center;padding:24px}</style>
</head>
<body>
<div id="first">Factory twin. The model is on its way.</div>
<div id="app"></div>
<script src="./app.js"></script>
</body>
</html>
`;

async function page() {
  await build({
    configFile: false,
    root: web,
    logLevel: "warn",
    plugins: [react()],
    publicDir: false,
    // The Tailwind setup of the dashboard has nothing to do here.
    css: { postcss: { plugins: [] } },
    define: { "process.env.NODE_ENV": JSON.stringify("production") },
    build: {
      outDir: out,
      emptyOutDir: false,
      target: "es2022",
      // Fonts go into the stylesheet: a sandboxed page can't load them as files.
      assetsInlineLimit: 200_000,
      lib: { entry: join(web, "src/twin/demo/main.tsx"), formats: ["iife"], name: "FactoryTwin", fileName: () => "app.js", cssFileName: "app" },
    },
  });
  writeFileSync(join(out, "index.html"), HTML);
  copyFileSync(join(web, "src/twin/fonts/OFL.txt"), join(out, "fonts-license.txt"));
}

if (only !== "--page") engine();
if (only !== "--engine") await page();
for (const f of ["index.html", "app.js", "app.css", "engine.js"]) {
  try {
    console.log(`${f.padEnd(12)} ${(statSync(join(out, f)).size / 1024).toFixed(0)} KB`);
  } catch {
    console.log(`${f.padEnd(12)} not built`);
  }
}
