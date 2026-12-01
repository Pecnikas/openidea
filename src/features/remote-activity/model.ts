import type { SessionSummary, VerifyReport } from "@/platform/ipc";
import { tx } from "@/platform/i18n";

export const KINDS = ["invoke", "forward", "transfer", "secret", "start", "seal"] as const;
export const ALL = "all";
/** The newest rows of the selection are kept: the backend returns at most this many per session. */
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

/** Local time with milliseconds. */
export function formatTime(ms: number, withDate = true): string {
  const d = new Date(ms);
  const time = `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}.${pad(d.getMilliseconds(), 3)}`;
  return withDate ? `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${time}` : time;
}

export function sessionLabel(s: SessionSummary): string {
  return `#${s.session} · ${formatTime(s.start, true).slice(0, 19)} · ${s.host}`;
}

/** Sessions that match the host and project pickers. */
export function matchSessions(all: readonly SessionSummary[], host: string, project: string): SessionSummary[] {
  return all.filter((s) => (host === ALL || s.host === host) && (project === ALL || s.project === project));
}

export function verifyLine(r: VerifyReport): string {
  const n = r.session;
  const records = r.records;
  if (!r.ok) return `#${n}: ${r.problem ?? tx("not valid")}`;
  return r.inProgress ? tx`#${n}: OK, ${records} records, in progress` : tx`#${n}: OK, ${records} records, sealed`;
}
