import type { Engine } from "./engine";
import { EngineError } from "./engine";
import type { AuthorOutcome, Finding, Plan, SimReport } from "./types";

/** Somebody who writes a program from a text: Claude. */
export interface Writer {
  write(prompt: string, signal: AbortSignal): Promise<unknown>;
}

export type WriterTrouble =
  /** Claude may not or can't be used here. Hide the box. */
  | "gone"
  /** Too many requests, or the viewer's limit is reached. */
  | "busy"
  | "stopped"
  /** The answer was no program. */
  | "garbled"
  | "failed";

export class WriterError extends Error {
  constructor(readonly trouble: WriterTrouble) {
    super(trouble);
  }
}

interface Sample {
  json(input: string, options?: { signal?: AbortSignal; cache?: boolean }): Promise<unknown>;
}

declare global {
  interface Window {
    claude?: { use(name: string): Promise<unknown> };
  }
}

const TROUBLE: Record<string, WriterTrouble> = {
  not_granted: "gone",
  sampling_disabled: "gone",
  not_declared: "gone",
  capability_disabled: "gone",
  capability_removed: "gone",
  rate_limited: "busy",
  cancelled: "stopped",
  invalid_json: "garbled",
};

/** Claude as a published page gets it, or `null` where there is none. */
export async function findClaude(): Promise<Writer | null> {
  try {
    const sample = (await window.claude?.use("sample")) as Sample | null | undefined;
    if (!sample) return null;
    return {
      async write(prompt, signal) {
        try {
          return await sample.json(prompt, { signal, cache: false });
        } catch (e) {
          throw new WriterError(TROUBLE[(e as { code?: string })?.code ?? ""] ?? "failed");
        }
      },
    };
  } catch {
    return null;
  }
}

export interface Round {
  plan: Plan | null;
  findings: Finding[];
  report: SimReport | null;
  accepted: boolean;
}

/** Text that a person typed, so that it can't look like a part of the prompt. */
const quoted = (text: string) => JSON.stringify(text.replace(/\s+/g, " ").trim().slice(0, 600));

export function prompt(briefing: string, current: Plan | null, wish: string, last: { answer: unknown; findings: Finding[] } | null): string {
  const parts = [briefing];
  // The engine writes `null` for what is not set, which the briefing doesn't know.
  if (current) parts.push(`## The program that runs now\n${JSON.stringify(current, (_, v: unknown) => v ?? undefined)}`);
  parts.push(
    `## What the owner wants changed\nThe owner of the factory said: ${quoted(wish)}\nChange the program so that it does this, and leave everything else as it is. If the steps can't do what the owner wants, do the closest thing they can.`,
  );
  if (last) {
    const lines = last.findings
      .map((f) => `- ${f.severity === "error" ? "Mistake" : "Note"}${f.step === null ? "" : `, step ${f.step}`}: ${f.message}`)
      .join("\n");
    parts.push(`## Your last answer\n${JSON.stringify(last.answer)}\n\n## What the check said about it\n${lines}\nWrite the whole program again, with the mistakes put right.`);
  }
  parts.push("Send the JSON object of the program and nothing else.");
  return parts.join("\n\n");
}

export const MOST_ROUNDS = 4;

/**
 * Claude writes, the engine checks, and what went wrong goes back to Claude, until the
 * engine accepts or the rounds are used up. The engine keeps only what it accepted.
 */
export async function changeProgram(o: {
  engine: Pick<Engine, "call">;
  writer: Writer;
  job: string;
  current: Plan | null;
  wish: string;
  hours?: number;
  signal: AbortSignal;
  onRound?: (rounds: Round[]) => void;
  onWriting?: (round: number) => void;
}): Promise<{ accepted: boolean; rounds: Round[] }> {
  const briefing = await o.engine.call<string>("briefing", { job_id: o.job });
  const rounds: Round[] = [];
  let last: { answer: unknown; findings: Finding[] } | null = null;
  for (let n = 0; n < MOST_ROUNDS; n++) {
    if (o.signal.aborted) throw new WriterError("stopped");
    o.onWriting?.(n + 1);
    let answer: unknown;
    try {
      answer = await o.writer.write(prompt(briefing, o.current, o.wish, last), o.signal);
    } catch (e) {
      if (!(e instanceof WriterError) || e.trouble !== "garbled") throw e;
      answer = null;
    }
    const round = await check(o, answer);
    rounds.push(round);
    o.onRound?.([...rounds]);
    if (round.accepted) return { accepted: true, rounds };
    last = { answer, findings: round.findings };
  }
  return { accepted: false, rounds };
}

async function check(o: { engine: Pick<Engine, "call">; job: string; hours?: number }, answer: unknown): Promise<Round> {
  const no = (message: string, code: string): Round => ({
    plan: null,
    findings: [{ severity: "error", step: null, code, message }],
    report: null,
    accepted: false,
  });
  if (typeof answer !== "object" || answer === null || Array.isArray(answer)) {
    return no("The answer was not one JSON object.", "not_a_plan");
  }
  // A program for another job would replace the wrong one.
  if ((answer as Partial<Plan>).job_id !== o.job) return no(`"job_id" must be "${o.job}".`, "wrong_job");
  try {
    const out = await o.engine.call<AuthorOutcome>("try_program", { plan: answer, ...(o.hours ? { hours: o.hours } : {}) });
    const last = out.rounds[out.rounds.length - 1];
    return { plan: (last?.plan ?? out.plan) || null, findings: last?.findings ?? [], report: out.report ?? last?.report ?? null, accepted: out.accepted };
  } catch (e) {
    if (e instanceof EngineError) return no(e.message, "not_a_plan");
    throw e;
  }
}
