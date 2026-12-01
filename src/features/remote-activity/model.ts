import type { Problem, SessionSummary, VerifyReport } from "@/platform/ipc";
import { tx } from "@/platform/i18n";

export const KINDS = [
  "invoke",
  "forward",
  "transfer",
  "secret",
  "terminal",
  "run",
  "mcp",
  "approval",
  "plugin",
  "start",
  "seal",
] as const;
export const ALL = "all";
/** The newest rows of the selection are kept; the backend also returns at most this many per session. */
export const MAX_ROWS = 5000;

export interface AuditRow {
  session: number;
  seq: number;
  ts: number;
  kind: string;
  src: string;
  /** The command, or what the record did. */
  what: string;
  paths: string[];
  ids: string;
  result: string;
  failed: boolean;
  ms: number | null;
}

const text = (v: unknown): string => (typeof v === "string" ? v : "");
const words = (v: unknown): string => (Array.isArray(v) ? v.filter((p) => typeof p === "string").join(" ") : "");
const exitCode = (r: Record<string, unknown>): string => (typeof r.code === "number" ? `exit ${r.code}` : "");

function describe(r: Record<string, unknown>): { what: string; result: string; failed: boolean } {
  const ok = r.ok === true;
  const outcome = { result: ok ? "ok" : text(r.error) || "error", failed: !ok };
  switch (r.kind) {
    case "invoke":
      return { what: text(r.cmd), ...outcome };
    case "forward": {
      const target = `${text(r.remoteHost)}:${String(r.remotePort ?? "")}`.replace(/^:/, "");
      const local = r.localPort == null ? "" : ` → ${String(r.localPort)}`;
      return { what: `${text(r.action)} ${target}${local} (${text(r.cause)})`, ...outcome };
    }
    case "transfer":
      return { what: `${text(r.action)} ${text(r.local)}`, ...outcome };
    case "secret": {
      const granted = r.granted === true;
      const name = text(r.name);
      return {
        what: `${text(r.op)} ${text(r.plugin)}${name ? `:${name}` : ""}`,
        result: granted ? "granted" : "denied",
        failed: !granted,
      };
    }
    case "terminal":
      return {
        what: `${resultWord(text(r.action))} ${text(r.shell)} ${text(r.cwd)}`.trim(),
        result: exitCode(r) || text(r.by),
        failed: false,
      };
    case "run": {
      const program = [text(r.program), words(r.args)].filter(Boolean).join(" ");
      return {
        what: `${resultWord(text(r.action))}${r.debug === true ? ` ${resultWord("debug")}` : ""} ${program}`.trim(),
        result: exitCode(r) || (typeof r.pid === "number" ? `pid ${r.pid}` : ""),
        failed: false,
      };
    }
    case "mcp":
      return { what: `${text(r.tool)} (${text(r.client)})`, ...outcome };
    case "approval": {
      const decision = text(r.decision);
      return {
        what: [text(r.tool), words(r.command)].filter(Boolean).join(" "),
        result: `${decision} (${text(r.by)})`,
        failed: decision === "blocked" || decision === "answeredNo",
      };
    }
    case "plugin":
      return { what: `${text(r.plugin)}: ${text(r.program)}`, result: text(r.action), failed: false };
    case "start":
      return { what: `${text(r.target)} ${text(r.host)}`, result: "", failed: false };
    case "seal":
      return { what: text(r.reason), result: "", failed: false };
    default:
      return { what: "", result: "", failed: false };
  }
}

function compactIds(ids: unknown): string {
  if (!ids || typeof ids !== "object") return "";
  return Object.entries(ids)
    .map(([k, v]) => `${k}=${String(v)}`)
    .join(" ");
}

/** A line of a session file; `null` when it is not a JSON object (the viewer skips it, Verify reports it). */
export function parseRecord(session: number, line: string): AuditRow | null {
  let r: unknown;
  try {
    r = JSON.parse(line);
  } catch {
    return null;
  }
  if (!r || typeof r !== "object" || Array.isArray(r)) return null;
  const rec = r as Record<string, unknown>;
  return {
    session,
    seq: typeof rec.seq === "number" ? rec.seq : 0,
    ts: typeof rec.ts === "number" ? rec.ts : 0,
    kind: text(rec.kind),
    src: text(rec.src),
    ...describe(rec),
    paths: Array.isArray(rec.paths) ? rec.paths.filter((p): p is string => typeof p === "string") : [],
    ids: compactIds(rec.ids),
    ms: typeof rec.ms === "number" ? rec.ms : null,
  };
}

export function filterRows(rows: readonly AuditRow[], kind: string): AuditRow[] {
  return kind === ALL ? [...rows] : rows.filter((r) => r.kind === kind);
}

const pad = (n: number, w = 2) => String(n).padStart(w, "0");

/** Local date and time with milliseconds. */
export function formatTime(ms: number): string {
  const d = new Date(ms);
  const time = `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}.${pad(d.getMilliseconds(), 3)}`;
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${time}`;
}

/** Newest first: by time, then session and sequence. */
export function newerFirst(a: AuditRow, b: AuditRow): number {
  return b.ts - a.ts || b.session - a.session || b.seq - a.seq;
}

export function sessionLabel(s: SessionSummary): string {
  const { records } = s;
  const count = records === 1 ? tx("1 record") : tx`${records} records`;
  const end = s.sealed ? tx("sealed") : tx("not sealed");
  return `#${s.session} · ${formatTime(s.start).slice(0, 19)} · ${s.host} · ${count} · ${end}`;
}

const RESULT_WORDS: Record<string, () => string> = {
  ok: () => tx("ok"),
  granted: () => tx("granted"),
  denied: () => tx("denied"),
  error: () => tx("error"),
  allowed: () => tx("allowed"),
  blocked: () => tx("blocked"),
  asked: () => tx("asked"),
  answeredYes: () => tx("answered yes"),
  answeredNo: () => tx("answered no"),
  cancelled: () => tx("cancelled"),
  policy: () => tx("policy"),
  bypass: () => tx("bypass"),
  user: () => tx("user"),
  agent: () => tx("agent"),
  plugin: () => tx("plugin"),
  opened: () => tx("opened"),
  exited: () => tx("exited"),
  started: () => tx("started"),
  debug: () => tx("debug"),
  build: () => tx("build"),
  run: () => tx("run"),
  processStarted: () => tx("process started"),
  unknownTool: () => tx("unknown tool"),
  failed: () => tx("failed"),
};

const resultWord = (w: string): string => (Object.hasOwn(RESULT_WORDS, w) ? RESULT_WORDS[w]!() : w);

/** The result column: the log's outcome words in the user's language, error codes as recorded. */
export function resultText(result: string): string {
  const count = /^(exit|pid) (-?\d+)$/.exec(result);
  if (count) {
    const n = count[2];
    return count[1] === "exit" ? tx`exit ${n}` : tx`pid ${n}`;
  }
  const decided = /^(\w+) \((\w+)\)$/.exec(result);
  if (decided) {
    const [, word, by] = decided;
    return `${resultWord(word!)} (${resultWord(by!)})`;
  }
  return resultWord(result);
}

/** What Verify found wrong, in the user's language. */
export function causeText(p: Problem): string {
  const { line, session, expected, found, detail, detail: error } = p;
  switch (p.code) {
    case "unreadable":
      return tx`Cannot read the file: ${error}`;
    case "empty":
      return tx("The file is empty");
    case "incomplete":
      return tx`Line ${line} is cut off: the file ends without a line break`;
    case "notJson":
      return tx`Line ${line} is not a record`;
    case "seqGap":
      return tx`Line ${line} has number ${found}, but ${expected} was due`;
    case "chainBreak":
      return tx`Line ${line} does not follow the line before it: that one was edited or removed`;
    case "noStart":
      return tx`Line ${line}: the first record is not a start`;
    case "afterSeal":
      return tx`Line ${line} comes after the seal`;
    case "notSealed":
      return tx("Not sealed: the IDE exited abnormally or the end of the file was removed");
    case "countMismatch":
      return tx`The seal at line ${line} counts ${found} records, but ${expected} are there`;
    case "missingSession":
      return tx`Session #${session} is missing from the numbering`;
    case "linkMismatch":
      return tx`This session says it followed session #${session}, whose seal is not the one it names`;
    case "sealMismatch":
      return tx`Session #${session} says it followed this one, whose seal is not the one it names`;
    case "writingStopped":
      return tx`Writing stopped (${detail}): the end of the file is missing`;
  }
}

/** Sessions that match the host and project pickers. */
export function matchSessions(all: readonly SessionSummary[], host: string, project: string): SessionSummary[] {
  return all.filter((s) => (host === ALL || s.host === host) && (project === ALL || s.project === project));
}

export function verifyLine(r: VerifyReport): string {
  const n = r.session;
  const records = r.records;
  if (!r.ok) {
    const cause = r.problem ? causeText(r.problem) : tx("not valid");
    return tx`#${n}: ${cause}`;
  }
  return r.inProgress ? tx`#${n}: OK, ${records} records, in progress` : tx`#${n}: OK, ${records} records, sealed`;
}
