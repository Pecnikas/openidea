import { describe, expect, it } from "vitest";
import type { SessionSummary, VerifyReport } from "@/platform/ipc";
import { ALL, filterRows, matchSessions, parseRecord, verifyLine } from "./model";

const invoke = JSON.stringify({
  v: 1,
  seq: 2,
  ts: 1_800_000_000_000,
  kind: "invoke",
  src: "desktop",
  prev: "0",
  cmd: "fs_write",
  trust: "trusted",
  paths: ["/a/b.rs", "/a/c.rs"],
  ids: { doc: 3, kind: "x" },
  ok: false,
  error: "notFound",
  ms: 4,
});

describe("parseRecord", () => {
  it("reads an invoke record", () => {
    expect(parseRecord(7, invoke)).toMatchObject({
      session: 7,
      seq: 2,
      kind: "invoke",
      what: "fs_write",
      paths: ["/a/b.rs", "/a/c.rs"],
      ids: "doc=3 kind=x",
      result: "notFound",
      failed: true,
      ms: 4,
    });
  });
  it("describes forward, transfer and secret records", () => {
    const forward = parseRecord(
      1,
      '{"kind":"forward","action":"open","remotePort":3000,"localPort":4000,"cause":"user","ok":true}',
    );
    expect(forward).toMatchObject({ what: "open 3000 → 4000 (user)", result: "ok", failed: false });
    const transfer = parseRecord(1, '{"kind":"transfer","action":"download","local":"/tmp/x","ok":true,"ms":9}');
    expect(transfer?.what).toBe("download /tmp/x");
    const secret = parseRecord(1, '{"kind":"secret","src":"host","op":"read","plugin":"p","name":"n","granted":false}');
    expect(secret).toMatchObject({ what: "read p:n", result: "denied", failed: true, src: "host" });
  });
  it("skips lines that are not records", () => {
    expect(parseRecord(1, "not json")).toBeNull();
    expect(parseRecord(1, "[1]")).toBeNull();
  });
});

describe("filtering", () => {
  const rows = [invoke, '{"kind":"seal","reason":"disconnect"}'].flatMap((l) => parseRecord(1, l) ?? []);
  it("filters by kind", () => {
    expect(filterRows(rows, ALL)).toHaveLength(2);
    expect(filterRows(rows, "seal").map((r) => r.what)).toEqual(["disconnect"]);
  });
  it("filters sessions by host and project", () => {
    const s = (session: number, host: string, project: string) => ({ session, host, project }) as SessionSummary;
    const all = [s(1, "a", "/p"), s(2, "b", "/p"), s(3, "a", "/q")];
    expect(matchSessions(all, "a", ALL).map((x) => x.session)).toEqual([1, 3]);
    expect(matchSessions(all, "a", "/q").map((x) => x.session)).toEqual([3]);
  });
});

describe("verifyLine", () => {
  const report = (r: Partial<VerifyReport>) =>
    ({
      session: 3,
      file: "f",
      ok: true,
      records: 12,
      sealed: true,
      inProgress: false,
      problem: null,
      ...r,
    }) as VerifyReport;
  it("writes OK and the problem", () => {
    expect(verifyLine(report({}))).toBe("#3: OK, 12 records, sealed");
    expect(verifyLine(report({ sealed: false, inProgress: true }))).toBe("#3: OK, 12 records, in progress");
    expect(verifyLine(report({ ok: false, problem: "line 5: prev mismatch" }))).toBe("#3: line 5: prev mismatch");
  });
});
