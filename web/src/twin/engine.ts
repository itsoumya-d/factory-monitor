import type { AuthorOutcome } from "./types";

/**
 * One door to the Rust engine. Every request has a method and parameters, see
 * `Twin::call` in crates/factory-twin.
 */
export interface Engine {
  readonly kind: "browser" | "server";
  call<T>(method: string, params?: object): Promise<T>;
  /**
   * Stops what is running. Calls that wait reject with {@link Cancelled}. The engine
   * goes on from the last finished request.
   */
  cancel(): void;
  dispose(): void;
}

/** The engine said no, in words for the owner. */
export class EngineError extends Error {}
export class Cancelled extends Error {
  constructor() {
    super("Stopped.");
  }
}
/** No engine is there at all. */
export class NoEngine extends Error {}

type Answer = { ok: unknown } | { error: string };

function unwrap<T>(answer: Answer): T {
  if ("error" in answer) throw new EngineError(answer.error);
  return answer.ok as T;
}

/** Requests that change the site, so that they can be made again after a stop. */
const CHANGES = new Set(["answer", "clear_answer", "set_brief", "forget_program"]);
const STARTS = new Set(["start_demo", "start_photos"]);

/** What has to be asked again to bring a fresh engine to the same point. */
export class Journal {
  private done: { method: string; params: object }[] = [];

  note(method: string, params: object, answer: unknown) {
    if (STARTS.has(method)) this.done = [{ method, params }];
    else if (CHANGES.has(method)) this.done.push({ method, params });
    else if (method === "try_program" && (answer as AuthorOutcome).accepted) {
      this.done.push({ method, params });
    }
  }

  entries(): readonly { method: string; params: object }[] {
    return this.done;
  }

  restore(done: { method: string; params: object }[]) {
    this.done = [...done];
  }
}

/** Set by the file that scripts/build-twin-demo.mjs writes. */
export interface EngineAsset {
  /** wasm-bindgen's `no-modules` glue. */
  glue: string;
  /** The WebAssembly module, base64. */
  wasm: string;
}

declare global {
  interface Window {
    __SHADO_TWIN__?: EngineAsset;
  }
}

const WORKER_MAIN = `
let engine;
onmessage = (e) => {
  const m = e.data;
  if (m.wasm) {
    try { wasm_bindgen.initSync({ module: m.wasm }); engine = new wasm_bindgen.Engine(); postMessage({ ready: true }); }
    catch (err) { postMessage({ failed: String(err) }); }
    return;
  }
  try { postMessage({ id: m.id, out: engine.call(m.method, m.params) }); }
  catch (err) { postMessage({ id: m.id, crashed: String(err) }); }
};`;

function loadScript(src: string): Promise<void> {
  return new Promise((resolve, reject) => {
    const s = document.createElement("script");
    s.src = src;
    s.onload = () => resolve();
    s.onerror = () => {
      s.remove();
      reject(new NoEngine(`Could not load ${src}.`));
    };
    document.head.append(s);
  });
}

let bytes: Promise<{ glue: string; wasm: Uint8Array }> | null = null;

function loadAsset(src: string) {
  bytes ??= (async () => {
    if (!window.__SHADO_TWIN__) await loadScript(src);
    const asset = window.__SHADO_TWIN__;
    if (!asset) throw new NoEngine("The engine file is empty.");
    const text = atob(asset.wasm);
    const wasm = new Uint8Array(text.length);
    for (let i = 0; i < text.length; i++) wasm[i] = text.charCodeAt(i);
    window.__SHADO_TWIN__ = undefined;
    return { glue: asset.glue, wasm };
  })();
  // A failed download may work the next time.
  bytes.catch(() => (bytes = null));
  return bytes;
}

interface Waiting {
  resolve(answer: string): void;
  reject(why: Error): void;
}

/** The Rust engine as WebAssembly, in a worker so that the page never freezes. */
export class WasmEngine implements Engine {
  readonly kind = "browser" as const;
  private worker: Promise<Worker> | null = null;
  private live: Worker | null = null;
  private waiting = new Map<number, Waiting>();
  private next = 1;
  private journal = new Journal();

  constructor(private readonly src: string) {}

  async call<T>(method: string, params: object = {}): Promise<T> {
    const worker = await (this.worker ??= this.start(!STARTS.has(method)));
    const answer = unwrap<T>(JSON.parse(await this.ask(worker, method, params)) as Answer);
    this.journal.note(method, params, answer);
    return answer;
  }

  cancel() {
    this.live?.terminate();
    this.live = this.worker = null;
    for (const w of this.waiting.values()) w.reject(new Cancelled());
    this.waiting.clear();
  }

  dispose() {
    this.cancel();
  }

  /** The requests that lead to where the site is now. */
  saved(): readonly { method: string; params: object }[] {
    return this.journal.entries();
  }

  /** Goes on from requests that were saved. They are made again before the next one. */
  restore(calls: { method: string; params: object }[]) {
    this.cancel();
    this.journal.restore(calls);
  }

  private ask(worker: Worker, method: string, params: object): Promise<string> {
    const id = this.next++;
    return new Promise((resolve, reject) => {
      this.waiting.set(id, { resolve, reject });
      worker.postMessage({ id, method, params: JSON.stringify(params) });
    });
  }

  private async start(replay: boolean): Promise<Worker> {
    try {
      const { glue, wasm } = await loadAsset(this.src);
      const url = URL.createObjectURL(new Blob([glue, WORKER_MAIN], { type: "text/javascript" }));
      const worker = new Worker(url);
      this.live = worker;
      await new Promise<void>((resolve, reject) => {
        worker.onmessage = (e: MessageEvent<{ ready?: boolean; failed?: string }>) =>
          e.data.ready ? resolve() : reject(new NoEngine(e.data.failed ?? "The engine did not start."));
        worker.onerror = (e) => reject(new NoEngine(e.message || "The engine did not start."));
        worker.postMessage({ wasm });
      });
      URL.revokeObjectURL(url);
      worker.onmessage = (e: MessageEvent<{ id: number; out?: string; crashed?: string }>) => {
        const w = this.waiting.get(e.data.id);
        this.waiting.delete(e.data.id);
        if (e.data.out !== undefined) w?.resolve(e.data.out);
        else {
          // After a crash the memory of the module can't be trusted.
          w?.reject(new EngineError("The calculation broke off. Please try that again."));
          this.cancel();
        }
      };
      if (replay) {
        for (const { method, params } of this.journal.entries()) await this.ask(worker, method, params);
      }
      return worker;
    } catch (e) {
      this.live?.terminate();
      this.live = this.worker = null;
      throw e;
    }
  }
}

/** The same engine behind the API server: `POST /api/v1/twin/{method}`. */
export class ApiEngine implements Engine {
  readonly kind = "server" as const;
  private abort = new AbortController();

  constructor(private readonly base = "/api/v1/twin") {}

  async call<T>(method: string, params: object = {}): Promise<T> {
    let answer: Answer | null = null;
    try {
      const res = await fetch(`${this.base}/${method}`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(params),
        signal: this.abort.signal,
      });
      if (res.status === 401) throw new NoEngine("The server wants a key.");
      answer = (await res.json()) as Answer;
    } catch (e) {
      if ((e as Error).name === "AbortError") throw new Cancelled();
      if (e instanceof NoEngine) throw e;
    }
    const known = answer !== null && typeof answer === "object";
    if (!known || !("ok" in answer! || typeof (answer as { error?: unknown }).error === "string")) {
      throw new NoEngine("The server does not answer.");
    }
    return unwrap<T>(answer!);
  }

  cancel() {
    this.abort.abort();
    this.abort = new AbortController();
  }

  dispose() {
    this.cancel();
  }
}

/** The server's engine when there is one, and the one in the browser otherwise. */
export async function pickEngine(src: string): Promise<Engine> {
  const api = new ApiEngine();
  try {
    await api.call("state");
    return api;
  } catch (e) {
    // "There is no scan yet" is an answer too.
    if (e instanceof EngineError) return api;
    return new WasmEngine(src);
  }
}
