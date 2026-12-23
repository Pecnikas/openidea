/**
 * Evaluates a JavaScript regular expression against a sample for Check RegExp. Matching runs in a
 * worker, which is terminated when an expression backtracks for too long; the engine is the webview's.
 */

export interface RegExpCheck {
  source: string;
  flags: string;
  sample: string;
}

/** `whole`: the expression matches the entire sample; `part`: `test()` is true for it, but only on part of it. */
export type RegExpResult = "whole" | "part" | "none" | "timeout" | "failed";

/** What the worker posts: `started` right before it evaluates, so its start-up doesn't count as matching time. */
export type RegExpWorkerMessage = "started" | RegExpResult;

export const REGEXP_TIMEOUT_MS = 1000;

/** The engine's syntax error for the expression, or null when it is valid. */
export function regexpError(source: string, flags: string): string | null {
  try {
    void new RegExp(source, flags);
    return null;
  } catch (e) {
    // The expression is in the field above the message: leave out the engine's copy of it.
    return (e instanceof Error ? e.message : String(e))
      .replace(/^Invalid regular expression: /, "")
      .replace(`/${source}/${flags}: `, "");
  }
}

export function evaluateRegExp({ source, flags, sample }: RegExpCheck): RegExpResult {
  // Sticky from 0 and not followed by anything, rather than `^…$`: those match at lines with the `m` flag.
  const whole = new RegExp(`(?:${source})(?![\\s\\S])`, `${flags.replace(/[gy]/g, "")}y`);
  if (whole.test(sample)) return "whole";
  return new RegExp(source, flags).test(sample) ? "part" : "none";
}

/** Checks in a worker; the returned function abandons the check. */
export function checkRegExp(check: RegExpCheck, done: (result: RegExpResult) => void): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let worker: Worker | null = null;
  const stop = () => {
    clearTimeout(timer);
    if (worker) worker.onmessage = worker.onerror = null;
    worker?.terminate();
    worker = null;
  };
  const finish = (result: RegExpResult) => {
    stop();
    done(result);
  };
  try {
    worker = new Worker(new URL("./regexpCheck.worker.ts", import.meta.url), { type: "module" });
    worker.onmessage = ({ data }: MessageEvent<RegExpWorkerMessage>) => {
      if (data === "started") timer = setTimeout(() => finish("timeout"), REGEXP_TIMEOUT_MS);
      else finish(data);
    };
    worker.onerror = () => finish("failed");
    worker.postMessage(check);
  } catch {
    finish("failed");
  }
  return stop;
}
