/** Runs an export as a cancellable background task: collect the files, ask about existing pages, render, write. */
import { createElement, Fragment, type ReactNode } from "react";
import type { Text } from "@codemirror/state";
import type { FileEntry } from "@/bindings";
import { whenAllSynced } from "@/editor/api";
import { createHtmlRenderer, type HtmlRenderer } from "@/editor/htmlExport";
import { toBase64 } from "@/platform/base64";
import { commandSession } from "@/platform/hostCommands";
import { tx } from "@/platform/i18n";
import { call, commands, isCancelled, isErrorKind, isTauri } from "@/platform/ipc";
import { basename, dirname } from "@/platform/project";
import { hostOs } from "@/platform/remote";
import { hasMachineRoute } from "@/platform/tauriCore";
import { hostTrash, type TrashSupport } from "@/platform/trash";
import { isWebMode } from "@/platform/webBridge";
import { notifications } from "@/workbench/contributions";
import { ask, confirm } from "@/workbench/messages";
import { queueTask, upsertTask } from "@/workbench/tasks";
import { deleteToTrash, overwriteNotice } from "@/workbench/trashDelete";
import { below, commonFolder, outermost, sameNameIgnoringCase, targetPath, virtualTargetPath } from "./paths";

/** A document taken from its editor. */
export interface ExportDocument {
  path: string;
  name: string;
  /** Not a file: a library class, an untitled document… */
  virtual: boolean;
  doc: Text;
  /** The selected parts; the whole document when absent. */
  ranges?: { from: number; to: number }[];
}

export type ExportSource = { kind: "document"; document: ExportDocument } | { kind: "files"; paths: string[] };

export interface ExportOptions {
  /** Absolute output directory. */
  out: string;
  lineNumbers: boolean;
  openInBrowser: boolean;
}

/** Bigger files are skipped: a page is several times the size of its text. */
export const MAX_FILE_BYTES = 5 * 1024 * 1024;
const WORKERS = 4;
const LISTED_NAMES = 5;
const QUEUE = "export-html";
const TITLE = "Exporting to HTML";

interface Job {
  source: string;
  target: string;
  document?: ExportDocument;
}

interface Issue {
  path: string;
  reason: string;
}

class Cancelled extends Error {}

const messageOf = (e: unknown) => (e instanceof Error ? e.message : String(e));

let seq = 0;

export async function exportToHtml(source: ExportSource, options: ExportOptions): Promise<void> {
  const id = `export-html-${++seq}`;
  try {
    await queueTask(QUEUE, { id, title: TITLE }, () => runExport(id, source, options));
  } catch (e) {
    if (isCancelled(e)) return;
    notifications().notify({ level: "error", title: "Cannot export to HTML", body: messageOf(e), userInitiated: true });
  }
}

/** Runs `work` over `items`, a few at a time; the first error stops the rest. */
async function eachParallel<T>(items: readonly T[], work: (item: T) => Promise<void>) {
  let next = 0;
  let failed = false;
  const worker = async () => {
    while (!failed && next < items.length) {
      try {
        // oxlint-disable-next-line no-await-in-loop -- one worker takes one item at a time
        await work(items[next++]!);
      } catch (e) {
        failed = true;
        throw e;
      }
    }
  };
  // Every worker has ended before the caller goes on, also after an error.
  const ends = await Promise.allSettled(Array.from({ length: Math.min(WORKERS, items.length) }, worker));
  const error = ends.find((end) => end.status === "rejected");
  if (error) throw error.reason;
}

async function runExport(id: string, source: ExportSource, { out, lineNumbers, openInBrowser }: ExportOptions) {
  const abort = new AbortController();
  const session = commandSession();
  // A window moved to another host must not write the rest there.
  const isCurrent = () => !abort.signal.aborted && session === commandSession();
  const check = () => {
    if (!isCurrent()) throw new Cancelled();
  };
  const progress = (message: string | null, fraction: number | null, done = false) =>
    upsertTask({ id, title: TITLE, message, fraction, done, cancel: () => abort.abort() });

  const written: string[] = [];
  const skipped: Issue[] = [];
  const failed: Issue[] = [];
  let kept = 0;
  let cancelled = false;
  let renderer: HtmlRenderer | null = null;
  let first: string | undefined;
  progress(tx("Looking for files…"), null);
  try {
    const trash = await hostTrash();
    let jobs: Job[];
    if (source.kind === "document") {
      const { document } = source;
      const target = document.virtual
        ? virtualTargetPath(document.name, out)
        : targetPath(document.path, dirname(document.path), out);
      jobs = [{ source: document.path, target, document }];
    } else {
      // Files are read with the unsaved text of their editors.
      await whenAllSynced();
      jobs = await collectJobs(source.paths, out, check, failed);
    }
    check();

    const existing = await existingTargets(jobs, check);
    if (existing.size) {
      const choice = await askOverwrite([...existing], trash, abort.signal);
      if (choice === "cancel") throw new Cancelled();
      if (choice === "skip") {
        jobs = jobs.filter((job) => !existing.has(job.target));
        kept = existing.size;
      }
    }

    renderer = await createHtmlRenderer();
    const { render } = renderer;
    let done = 0;
    let replacing = Promise.resolve();
    await eachParallel(jobs, async (job) => {
      check();
      const name = basename(job.source);
      progress(name, done / jobs.length);
      try {
        const reason = job.document ? null : await unsupported(job.source);
        if (reason) {
          skipped.push({ path: job.source, reason });
          return;
        }
        const { document } = job;
        const text = document?.doc ?? (await call(commands.fsReadText(job.source)));
        const title = document?.name ?? name;
        const html = await render({ path: job.source, title, text, ranges: document?.ranges, lineNumbers }, isCurrent);
        if (html === null) throw new Cancelled();
        const data = toBase64(new TextEncoder().encode(html));
        check();
        const create = async () => void (await call(commands.fsCreateFileBytes(job.target, data)));
        if (existing.has(job.target)) {
          // One at a time: a Trash that refuses a file asks about it.
          const turn = replacing.then(async () => {
            check();
            return replaceFile(job.target, create, trash);
          });
          replacing = turn.then(
            () => {},
            () => {},
          );
          if (!(await turn)) {
            kept++;
            return;
          }
        } else await create();
        written.push(job.target);
      } catch (e) {
        if (e instanceof Cancelled) throw e;
        check();
        failed.push({ path: job.source, reason: messageOf(e) });
      } finally {
        done++;
        if (isCurrent()) progress(name, done / jobs.length);
      }
    });
    check();
    // In the order of the files, not in the order they were finished.
    first = jobs.find((job) => written.includes(job.target))?.target;
  } catch (e) {
    if (!(e instanceof Cancelled)) throw e;
    cancelled = true;
  } finally {
    renderer?.dispose();
    progress(null, null, true);
  }

  report({ out, written, skipped, failed, kept, cancelled });
  if (openInBrowser && first) await openPage(first);
}

/** Why a file has no page: null for text of a reasonable size. */
async function unsupported(path: string): Promise<string | null> {
  const { binary, size } = await call(commands.fsProbe(path));
  if (binary) return tx("Binary file");
  if (size > MAX_FILE_BYTES) return tx("Larger than 5 MB");
  return null;
}

async function collectJobs(paths: string[], out: string, check: () => void, failed: Issue[]): Promise<Job[]> {
  const roots = outermost(paths);
  const files: string[] = [];
  for (const root of roots) {
    check();
    try {
      // oxlint-disable-next-line no-await-in-loop -- in selection order
      if (await isDirectory(root)) await walk(root, out, files, check, failed);
      else files.push(root);
    } catch (e) {
      if (e instanceof Cancelled) throw e;
      failed.push({ path: root, reason: messageOf(e) });
    }
  }
  const base = commonFolder(roots);
  const jobs = files.map((source) => ({ source, target: targetPath(source, base, out) }));
  // Pages of an earlier export into the exported directory itself.
  const targets = new Set(jobs.map((job) => job.target));
  return jobs.filter((job) => !targets.has(job.source));
}

async function isDirectory(path: string): Promise<boolean> {
  const kind = await call(commands.fsEntryKind(path));
  if (kind !== "symlink") return kind === "dir";
  return (await entryOf(path))?.targetKind === "dir";
}

async function entryOf(path: string): Promise<FileEntry | undefined> {
  const siblings = await call(commands.fsReadDir(dirname(path))).catch((): FileEntry[] => []);
  return siblings.find((entry) => entry.path === path);
}

/** Adds the files below `root`, without ignored and excluded ones (unless `root` is such itself) and the output directory. */
async function walk(root: string, out: string, files: string[], check: () => void, failed: Issue[]) {
  const self = await entryOf(root);
  const isOutput = async (dir: string) =>
    dir === out || (sameNameIgnoringCase(dir, out) && (await call(commands.fsSameFile(dir, out)).catch(() => false)));
  const visit = async (dir: string) => {
    check();
    let entries: FileEntry[];
    try {
      entries = await call(commands.fsReadDir(dir));
    } catch (e) {
      failed.push({ path: dir, reason: messageOf(e) });
      return;
    }
    for (const entry of entries) {
      if (entry.name === ".git") continue;
      if (entry.excluded ? !self?.excluded : entry.ignored && !self?.ignored) continue;
      if (entry.kind === "dir") {
        // oxlint-disable-next-line no-await-in-loop -- in tree order
        if (!(await isOutput(entry.path))) await visit(entry.path);
      } else if (entry.kind === "file" || entry.targetKind === "file") files.push(entry.path);
      // Linked directories are left out: they can lead back here.
    }
  };
  await visit(root);
}

/** The targets of `jobs` that are files already. A directory of that name can't be replaced: writing reports it. */
async function existingTargets(jobs: readonly Job[], check: () => void): Promise<Set<string>> {
  const byDir = new Map<string, Job[]>();
  for (const job of jobs) {
    const dir = dirname(job.target);
    const group = byDir.get(dir);
    if (group) group.push(job);
    else byDir.set(dir, [job]);
  }
  const os = hostOs();
  const key = os === "windows" || os === "macos" ? (name: string) => name.toLowerCase() : (name: string) => name;
  const existing = new Set<string>();
  await eachParallel([...byDir], async ([dir, group]) => {
    check();
    let entries: FileEntry[];
    try {
      entries = await call(commands.fsReadDir(dir));
    } catch (e) {
      if (isErrorKind(e, "notFound")) return;
      throw e;
    }
    const names = new Set(entries.filter((entry) => entry.kind !== "dir").map((entry) => key(entry.name)));
    for (const job of group) if (names.has(key(basename(job.target)))) existing.add(job.target);
  });
  return existing;
}

async function askOverwrite(
  paths: readonly string[],
  trash: TrashSupport,
  signal: AbortSignal,
): Promise<"overwrite" | "skip" | "cancel"> {
  const notice = overwriteNotice(trash);
  if (paths.length === 1) {
    const name = basename(paths[0]!);
    const ok = await confirm({
      title: "File Already Exists",
      message: lines(tx`File '${name}' already exists. Do you want to overwrite it?`, notice),
      ok: "Overwrite",
      icon: "warning",
      signal,
    });
    return ok ? "overwrite" : "cancel";
  }
  const count = paths.length;
  const { button } = await ask({
    title: "Files Already Exist",
    body: lines(tx`${count} files already exist in the output directory. Do you want to overwrite them?`, notice),
    icon: "warning",
    buttons: [
      { id: "overwrite", label: "Overwrite", primary: true },
      { id: "skip", label: "Skip" },
    ],
    signal,
  });
  return button === "overwrite" || button === "skip" ? button : "cancel";
}

/** Moves the old page to the Trash and writes the new one, or puts the old one back; false when it was kept. */
async function replaceFile(path: string, create: () => Promise<void>, trash: TrashSupport): Promise<boolean> {
  const { deleted, failed } = await deleteToTrash(
    [path],
    (p, permanently) => call(commands.fsDeleteWithUndo(p, permanently)),
    trash === "none",
  );
  if (failed[0]) throw failed[0].error;
  if (!deleted[0]) return false;
  try {
    await create();
  } catch (e) {
    await call(commands.fsUndoDelete(deleted[0].value)).catch(() => {});
    throw e;
  }
  return true;
}

function lines(...items: (string | null)[]): ReactNode {
  const shown = items.filter((item) => item !== null);
  return shown.map((item, i) => createElement(Fragment, { key: i }, i > 0 && createElement("br"), item));
}

function issueLines(heading: string, issues: readonly Issue[], out: string): string[] {
  if (!issues.length) return [];
  const base = commonFolder([...issues.map((issue) => issue.path), out]);
  const listed = issues.slice(0, LISTED_NAMES).map(({ path, reason }) => `${below(path, base) ?? path}: ${reason}`);
  const rest = issues.length - listed.length;
  return [heading, ...listed, ...(rest > 0 ? [tx`…and ${rest} more`] : [])];
}

function report(result: {
  out: string;
  written: string[];
  skipped: Issue[];
  failed: Issue[];
  kept: number;
  cancelled: boolean;
}) {
  const { out, written, skipped, failed, kept, cancelled } = result;
  // Cancelled before anything was written: the user knows.
  if (cancelled && !written.length && !failed.length) return;
  const count = written.length;
  const [path] = written;
  const summary =
    count === 1
      ? tx`Exported to ${path}`
      : count > 1
        ? tx`Exported ${count} files to ${out}`
        : tx("No files were exported.");
  notifications().notify({
    level: failed.length ? "error" : skipped.length || cancelled || !count ? "warning" : "info",
    title: cancelled ? "Export to HTML cancelled" : "Export to HTML",
    body: lines(
      summary,
      kept ? tx`Existing files kept: ${kept}` : null,
      ...issueLines(tx`Skipped: ${skipped.length}`, skipped, out),
      ...issueLines(tx`Failed: ${failed.length}`, failed, out),
    ),
    actions:
      count === 1 && !cancelled && canOpenInBrowser()
        ? [{ label: "Open in Browser", run: () => void openPage(path!) }]
        : [],
    key: "export-html",
    userInitiated: true,
  });
}

/** The browser is this desktop's: a phone or a page of the web server has no command to start one. */
export const canOpenInBrowser = () => isTauri() && !isWebMode() && !hasMachineRoute();

async function openPage(path: string) {
  try {
    await call(commands.webOpen(await call(commands.webUrl(path)), null));
  } catch (e) {
    notifications().notify({
      level: "error",
      title: "Cannot open the browser",
      body: messageOf(e),
      key: "web-open",
    });
  }
}
