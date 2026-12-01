import { describe, expect, it } from "vitest";
import type { Problem, ProblemCode, SessionSummary, VerifyReport } from "@/platform/ipc";
import { setLocale } from "@/platform/i18n";
import { ALL, causeText, filterRows, matchSessions, newerFirst, parseRecord, resultText, verifyLine } from "./model";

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
  it("describes the records the host reports", () => {
    const run = parseRecord(
      1,
      '{"kind":"run","src":"host","action":"started","program":"mysql","args":["-p***","db"],"pid":7,"debug":true}',
    );
    expect(run).toMatchObject({ what: "started debug mysql -p*** db", result: "pid 7", src: "host" });
    const exited = parseRecord(1, '{"kind":"terminal","src":"host","action":"exited","code":1}');
    expect(exited).toMatchObject({ what: "exited", result: "exit 1" });
    const mcp = parseRecord(1, '{"kind":"mcp","tool":"run_command","client":"c","ok":false,"error":"failed"}');
    expect(mcp).toMatchObject({ what: "run_command (c)", result: "failed", failed: true, paths: [] });
    const approval = parseRecord(
      1,
      '{"kind":"approval","tool":"execute","command":["rm","-rf"],"decision":"blocked","by":"policy"}',
    );
    expect(approval).toMatchObject({ what: "execute rm -rf", result: "blocked (policy)", failed: true });
    expect(parseRecord(1, '{"kind":"plugin","plugin":"p","program":"/bin/x","action":"processStarted"}')?.what).toBe(
      "p: /bin/x",
    );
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
    expect(verifyLine(report({ ok: false, problem: problem("seqGap") }))).toBe(
      "#3: Line 5 has number 9, but 6 was due",
    );
  });
});

const problem = (code: ProblemCode): Problem => ({
  code,
  line: 5,
  session: 2,
  expected: 6,
  found: 9,
  detail: "denied",
});
const CODES: ProblemCode[] = [
  "unreadable",
  "empty",
  "incomplete",
  "notJson",
  "seqGap",
  "chainBreak",
  "noStart",
  "afterSeal",
  "notSealed",
  "countMismatch",
  "missingSession",
  "linkMismatch",
  "sealMismatch",
  "writingStopped",
];

describe("causeText", () => {
  it("words every cause in English and in Chinese", async () => {
    const en = CODES.map((c) => causeText(problem(c)));
    expect(new Set(en).size).toBe(CODES.length);
    expect(en.join("\n")).not.toMatch(/null|undefined|\{/);
    await setLocale("zh");
    const zh = CODES.map((c) => causeText(problem(c)));
    zh.forEach((t, i) => expect(t, CODES[i]).toMatch(/[\u4e00-\u9fff]/));
    expect(resultText("granted")).toBe("已允许");
    expect(resultText("notFound")).toBe("notFound");
    expect(resultText("blocked (policy)")).toBe("已拦截 (策略)");
    expect(resultText("exit 1")).toBe("退出码 1");
    expect(resultText("pid 7")).toBe("进程号 7");
    expect(resultText("processStarted")).toBe("已启动进程");
    const run = parseRecord(1, '{"kind":"run","src":"host","action":"started","program":"go","debug":true}');
    expect(run?.what).toBe("已启动 调试 go");
    expect(parseRecord(1, '{"kind":"terminal","action":"opened","shell":"sh"}')?.what).toBe("已打开 sh");
    await setLocale("en");
  });
});

describe("newerFirst", () => {
  it("orders by time, then session, then sequence", () => {
    const r = (ts: number, session: number, seq: number) => ({ ts, session, seq }) as never;
    const rows = [r(1, 1, 5), r(2, 1, 1), r(2, 2, 0), r(2, 2, 3)];
    expect(rows.sort(newerFirst)).toEqual([r(2, 2, 3), r(2, 2, 0), r(2, 1, 1), r(1, 1, 5)]);
  });
});
