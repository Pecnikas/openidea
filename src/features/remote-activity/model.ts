import type { Problem, SessionSummary, VerifyReport } from "@/platform/ipc";
import { tx } from "@/platform/i18n";

export const KINDS = ["invoke", "forward", "transfer", "secret", "start", "seal"] as const;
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

/** The result column: the log's outcome words in the user's language, error codes as recorded. */
export function resultText(result: string): string {
  switch (result) {
    case "ok":
      return tx("ok");
    case "granted":
      return tx("granted");
    case "denied":
      return tx("denied");
    case "error":
      return tx("error");
    default:
      return result;
  }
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
