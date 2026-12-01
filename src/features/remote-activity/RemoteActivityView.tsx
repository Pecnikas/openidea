/**
 * Remote Activity tool window: the recorded remote sessions (desktop audit log), read only.
 * Filters, a virtualised table of the newest rows, and Verify of the hash chains.
 */
import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import clsx from "clsx";
import { useVirtualizer } from "@tanstack/react-virtual";
import { executeAction } from "@/platform/actions";
import { commands } from "@/platform/ipc";
import type { RemoteAuditStatus, SessionSummary, VerifyReport } from "@/platform/ipc";
import { useTx } from "@/platform/i18n";
import { Button, EmptyState, IconButton, Select, T, selectableText } from "@/ui";
import {
  ALL,
  KINDS,
  MAX_ROWS,
  filterRows,
  formatTime,
  matchSessions,
  newerFirst,
  parseRecord,
  resultText,
  sessionLabel,
  verifyLine,
  type AuditRow,
} from "./model";
import { view } from "./bridge";
import styles from "./RemoteActivity.module.css";

const ROW_HEIGHT = 22;

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

const unique = (values: string[]) => [...new Set(values)];

export function RemoteActivityView() {
  const tx = useTx();
  const [sessions, setSessions] = useState<SessionSummary[] | null>(null);
  const [status, setStatus] = useState<RemoteAuditStatus | null>(null);
  const [host, setHost] = useState(ALL);
  const [project, setProject] = useState(ALL);
  const [session, setSession] = useState(ALL);
  const [kind, setKind] = useState(ALL);
  const [rows, setRows] = useState<AuditRow[]>([]);
  const [verified, setVerified] = useState<{ scope: SessionSummary[]; list: VerifyReport[] } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [active, setActive] = useState(0);
  const scrollRef = useRef<HTMLDivElement>(null);

  const refresh = useCallback(() => {
    setError(null);
    void Promise.all([commands.remoteAuditSessions(), commands.remoteAuditStatus()]).then(
      ([list, st]) => {
        setSessions(list);
        setStatus(st);
      },
      (e: unknown) => setError(message(e)),
    );
  }, []);
  useEffect(refresh, [refresh]);

  const all = useMemo(() => sessions ?? [], [sessions]);
  const matching = useMemo(() => matchSessions(all, host, project), [all, host, project]);
  const selected = useMemo(
    () => (session === ALL ? matching : matching.filter((s) => String(s.session) === session)),
    [matching, session],
  );

  // Results belong to the selection they were made for: any filter or data change drops them.
  const reports = verified?.scope === selected ? verified.list : [];

  useEffect(() => {
    if (sessions === null) return;
    let live = true;
    void (async () => {
      let loaded: AuditRow[] = [];
      try {
        // Unsealed sessions first: an older session that is still open can hold the newest records.
        const order = [...selected].reverse().sort((a, b) => Number(a.sealed) - Number(b.sealed));
        for (const s of order) {
          if (loaded.length >= MAX_ROWS && s.sealed) break;
          // oxlint-disable-next-line no-await-in-loop -- newest first, and stop once the limit is reached
          const lines = await commands.remoteAuditRecords(s.session);
          if (!live) return;
          loaded.push(...lines.flatMap((line) => parseRecord(s.session, line) ?? []));
        }
      } catch (e) {
        if (live) setError(message(e));
      }
      if (live) {
        loaded = loaded.sort(newerFirst).slice(0, MAX_ROWS);
        setRows(loaded);
        setActive(0);
      }
    })();
    return () => {
      live = false;
    };
  }, [sessions, selected]);

  const shown = useMemo(() => filterRows(rows, kind), [rows, kind]);
  const virtualizer = useVirtualizer({
    count: shown.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ROW_HEIGHT,
    overscan: 16,
  });

  const verify = useCallback(() => {
    if (!selected.length) return;
    setError(null);
    const scope = selected;
    const chosen = new Set(scope.map((s) => s.session));
    void commands.remoteAuditVerify(null).then(
      (list) =>
        setVerified({ scope, list: scope.length === all.length ? list : list.filter((r) => chosen.has(r.session)) }),
      (e: unknown) => setError(message(e)),
    );
  }, [selected, all]);
  useEffect(() => {
    view.verify = verify;
    view.refresh = refresh;
    return () => {
      delete view.verify;
      delete view.refresh;
    };
  }, [verify, refresh]);

  const move = (to: number) => {
    const next = Math.max(0, Math.min(to, shown.length - 1));
    setActive(next);
    virtualizer.scrollToIndex(next);
  };
  const onKeyDown = (e: KeyboardEvent) => {
    const page = Math.max(1, Math.floor((scrollRef.current?.clientHeight ?? ROW_HEIGHT) / ROW_HEIGHT) - 1);
    const to: Record<string, number> = {
      ArrowDown: active + 1,
      ArrowUp: active - 1,
      PageDown: active + page,
      PageUp: active - page,
      Home: 0,
      End: shown.length - 1,
    };
    const next = to[e.key];
    if (next === undefined) return;
    e.preventDefault();
    move(next);
  };

  const hostOptions = [
    { value: ALL, label: "All hosts" },
    ...unique(all.map((s) => s.host)).map((value) => ({ value, label: value, verbatim: true })),
  ];
  const projectOptions = [
    { value: ALL, label: "All projects" },
    ...unique(matchSessions(all, host, ALL).map((s) => s.project)).map((value) => ({
      value,
      label: value,
      verbatim: true,
    })),
  ];
  const sessionOptions = [
    { value: ALL, label: "All sessions" },
    ...[...matching].reverse().map((s) => ({ value: String(s.session), label: sessionLabel(s), verbatim: true })),
  ];
  const kindOptions = [
    { value: ALL, label: "All kinds" },
    ...KINDS.map((value) => ({ value, label: value, verbatim: true })),
  ];
  const limit = MAX_ROWS.toLocaleString();
  const hasWsl = selected.some((s) => s.target === "wsl");
  const multiple = selected.length > 1;

  return (
    <div className={styles.view}>
      <div className={styles.toolbar}>
        <Select
          className={styles.picker}
          aria-label="Host"
          value={host}
          options={hostOptions}
          onChange={(v) => {
            setHost(v);
            setProject(ALL);
            setSession(ALL);
          }}
        />
        <Select
          className={styles.picker}
          aria-label="Project"
          value={project}
          options={projectOptions}
          onChange={(v) => {
            setProject(v);
            setSession(ALL);
          }}
        />
        <Select
          className={styles.session}
          aria-label="Session"
          value={session}
          options={sessionOptions}
          onChange={setSession}
        />
        <Select className={styles.kind} aria-label="Kind" value={kind} options={kindOptions} onChange={setKind} />
        <Button
          size="small"
          icon="check"
          disabled={!selected.length}
          onClick={() => void executeAction("remoteActivity.verify")}
        >
          Verify
        </Button>
        <IconButton icon="refresh" size="small" action="remoteActivity.refresh" />
      </div>

      <div className={styles.statusLine}>
        <span>{status?.enabledNow ? <T>Recording new sessions</T> : <T>Not recording new sessions</T>}</span>
        {status && <span className={clsx(styles.folder, selectableText)}>{status.folder}</span>}
        {hasWsl && (
          <span>
            <T>WSL can reach this folder; only the hash chain protects these records.</T>
          </span>
        )}
      </div>

      {reports.length > 0 && (
        <div className={clsx(styles.reports, selectableText)} role="status">
          {reports.map((r, i) => (
            // oxlint-disable-next-line react/no-array-index-key -- a session can appear twice in one result
            <div key={`${r.session}-${i}`} className={r.ok ? undefined : styles.error}>
              {verifyLine(r)}
            </div>
          ))}
        </div>
      )}
      {error && <div className={styles.error}>{error}</div>}

      {sessions !== null && !sessions.length ? (
        <EmptyState
          title="No remote sessions recorded."
          actions={
            <Button size="small" onClick={() => void executeAction("file.settings", "tools.remoteDevelopment")}>
              Open Remote Development settings
            </Button>
          }
        >
          <span>
            <T>Turn on Keep an audit log of remote actions in Settings › Tools › Remote Development.</T>
          </span>
        </EmptyState>
      ) : (
        <div
          ref={scrollRef}
          className={clsx(styles.table, selectableText)}
          role="grid"
          aria-label={tx("Remote activity")}
          aria-rowcount={shown.length}
          aria-activedescendant={shown.length ? `audit-row-${active}` : undefined}
          tabIndex={0}
          onKeyDown={onKeyDown}
        >
          <div className={clsx(styles.row, styles.head)} role="row">
            <span className={styles.time}>
              <T>Time</T>
            </span>
            <span className={styles.kindCol}>
              <T>Kind</T>
            </span>
            <span className={styles.src}>
              <T>Source</T>
            </span>
            <span className={styles.what}>
              <T>Command / action</T>
            </span>
            <span className={styles.paths}>
              <T>Paths</T>
            </span>
            <span className={styles.ids}>
              <T>Ids</T>
            </span>
            <span className={styles.result}>
              <T>Result</T>
            </span>
            <span className={styles.ms}>ms</span>
          </div>
          <div className={styles.canvas} style={{ height: virtualizer.getTotalSize() }}>
            {virtualizer.getVirtualItems().map((item) => {
              const r = shown[item.index]!;
              const paths = r.paths.join(", ");
              return (
                <div
                  key={`${r.session}-${r.seq}`}
                  id={`audit-row-${item.index}`}
                  role="row"
                  aria-rowindex={item.index + 1}
                  aria-selected={item.index === active}
                  data-index={item.index}
                  className={clsx(styles.row, item.index === active && styles.active, r.failed && styles.failed)}
                  style={{ transform: `translateY(${item.start}px)`, height: ROW_HEIGHT }}
                  onClick={() => setActive(item.index)}
                >
                  <span className={styles.time} role="gridcell">
                    {formatTime(r.ts)}
                    {multiple && <span className={styles.dim}> #{r.session}</span>}
                  </span>
                  <span className={styles.kindCol} role="gridcell">
                    {r.kind}
                  </span>
                  <span className={styles.src} role="gridcell">
                    {r.src}
                  </span>
                  <span className={styles.what} role="gridcell" title={r.what}>
                    {r.what}
                  </span>
                  <span className={styles.paths} role="gridcell" title={paths}>
                    {paths}
                  </span>
                  <span className={styles.ids} role="gridcell" title={r.ids}>
                    {r.ids}
                  </span>
                  <span className={styles.result} role="gridcell">
                    {resultText(r.result)}
                  </span>
                  <span className={styles.ms} role="gridcell">
                    {r.ms ?? ""}
                  </span>
                </div>
              );
            })}
          </div>
        </div>
      )}
      <div className={styles.footer}>
        <span>{shown.length === rows.length ? rows.length : `${shown.length} / ${rows.length}`}</span>
        {rows.length >= MAX_ROWS && <span>{tx`Showing the newest ${limit} records.`}</span>}
      </div>
    </div>
  );
}
