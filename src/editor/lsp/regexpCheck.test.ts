import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { checkRegExp, evaluateRegExp, REGEXP_TIMEOUT_MS, regexpError, type RegExpWorkerMessage } from "./regexpCheck";

const evaluate = (source: string, flags: string, sample: string) => evaluateRegExp({ source, flags, sample });

describe("evaluateRegExp", () => {
  it("tells a match of the whole sample from a match of a part of it", () => {
    expect(evaluate("\\d+", "", "123")).toBe("whole");
    expect(evaluate("\\d+", "", "a 123")).toBe("part");
    expect(evaluate("\\d+", "", "abc")).toBe("none");
    expect(evaluate("a*", "", "")).toBe("whole");
    // A longer alternative is found even when a shorter one comes first.
    expect(evaluate("a|ab", "", "ab")).toBe("whole");
    expect(evaluate("(a)|b\\1c", "", "bc")).toBe("whole");
  });

  it("respects the flags of the literal", () => {
    expect(evaluate("abc", "", "ABC")).toBe("none");
    expect(evaluate("abc", "i", "ABC")).toBe("whole");
    expect(evaluate("a.b", "", "a\nb")).toBe("none");
    expect(evaluate("a.b", "s", "a\nb")).toBe("whole");
    expect(evaluate("^b$", "", "a\nb")).toBe("none");
    // `^` and `$` match at the line, which is not the whole sample.
    expect(evaluate("^b$", "m", "a\nb")).toBe("part");
    expect(evaluate("^b$", "m", "b\na")).toBe("part");
    expect(evaluate("^.$", "u", "😀")).toBe("whole");
    expect(evaluate("^.$", "", "😀")).toBe("none");
    expect(evaluate("b", "y", "ab")).toBe("none");
    expect(evaluate("b", "g", "ab")).toBe("part");
  });
});

describe("regexpError", () => {
  it("reports syntax and flag errors without repeating the expression", () => {
    expect(regexpError("a+", "gi")).toBeNull();
    expect(regexpError("", "")).toBeNull();
    expect(regexpError("(a", "g")).toBe("Unterminated group");
    expect(regexpError("a)(b", "")).toMatch(/Unmatched/);
    expect(regexpError("a", "gg")).toMatch(/flags/i);
  });
});

describe("checkRegExp", () => {
  class FakeWorker {
    static last: FakeWorker;
    onmessage: ((e: { data: RegExpWorkerMessage }) => void) | null = null;
    onerror: (() => void) | null = null;
    postMessage = vi.fn();
    terminate = vi.fn();
    constructor() {
      FakeWorker.last = this;
    }
  }
  const check = { source: "a", flags: "", sample: "a" };

  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal("Worker", FakeWorker);
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("terminates the worker and reports a timeout, counted from the start of the evaluation", () => {
    const done = vi.fn();
    checkRegExp(check, done);
    const worker = FakeWorker.last;
    vi.advanceTimersByTime(REGEXP_TIMEOUT_MS * 5);
    expect(done).not.toHaveBeenCalled();
    worker.onmessage!({ data: "started" });
    vi.advanceTimersByTime(REGEXP_TIMEOUT_MS);
    expect(done.mock.calls).toEqual([["timeout"]]);
    expect(worker.terminate).toHaveBeenCalledOnce();
  });

  it("reports the worker's answer, and nothing once abandoned", () => {
    const done = vi.fn();
    checkRegExp(check, done);
    FakeWorker.last.onmessage!({ data: "started" });
    FakeWorker.last.onmessage!({ data: "whole" });
    vi.advanceTimersByTime(REGEXP_TIMEOUT_MS * 2);
    expect(done.mock.calls).toEqual([["whole"]]);

    const abandon = checkRegExp(check, done);
    FakeWorker.last.onmessage!({ data: "started" });
    abandon();
    vi.advanceTimersByTime(REGEXP_TIMEOUT_MS * 2);
    expect(done).toHaveBeenCalledOnce();
    expect(FakeWorker.last.terminate).toHaveBeenCalledOnce();
  });

  it("reports a worker that cannot run", () => {
    const done = vi.fn();
    checkRegExp(check, done);
    FakeWorker.last.onerror!();
    expect(done.mock.calls).toEqual([["failed"]]);
  });
});
