/** Export to HTML: what to export, the output directory, line numbers, open in the browser. */
import { useState } from "react";
import { create } from "zustand";
import { choosePath } from "@/platform/choosePath";
import { tx } from "@/platform/i18n";
import { call, commands, isTauri } from "@/platform/ipc";
import { ipcPath } from "@/platform/paths";
import { basename, useProject } from "@/platform/project";
import { Checkbox, Dialog, IconButton, Input, RadioGroup, T } from "@/ui";
import { joinPath, resolveDirectory } from "./paths";
import { canOpenInBrowser, exportToHtml, type ExportDocument, type ExportSource } from "./run";
import styles from "./ExportDialog.module.css";

const useRequest = create<{ source: ExportSource | null; seq: number }>(() => ({ source: null, seq: 0 }));

export function openExportDialog(source: ExportSource) {
  useRequest.setState((s) => ({ source, seq: s.seq + 1 }));
}

const close = () => useRequest.setState({ source: null });

const OPTIONS_KEY = "openidea.exportHtml.options";
const DIRECTORY_KEY = "openidea.exportHtml.directory:";
/** The output directory's default name below the project, as in IDEA. */
const DEFAULT_DIRECTORY = "exportToHTML";

interface StoredOptions {
  lineNumbers: boolean;
  openInBrowser: boolean;
}

function loadOptions(): StoredOptions {
  const defaults = { lineNumbers: true, openInBrowser: false };
  try {
    const stored = JSON.parse(localStorage.getItem(OPTIONS_KEY) ?? "{}") as Partial<StoredOptions>;
    return {
      lineNumbers: stored.lineNumbers ?? defaults.lineNumbers,
      openInBrowser: stored.openInBrowser ?? defaults.openInBrowser,
    };
  } catch {
    return defaults;
  }
}

function initialDirectory(root: string | null): string {
  try {
    const stored = localStorage.getItem(DIRECTORY_KEY + (root ?? ""));
    if (stored) return stored;
  } catch {
    /* storage unavailable */
  }
  return root ? joinPath(root, DEFAULT_DIRECTORY) : "";
}

function remember(root: string | null, directory: string, options: StoredOptions) {
  try {
    localStorage.setItem(OPTIONS_KEY, JSON.stringify(options));
    localStorage.setItem(DIRECTORY_KEY + (root ?? ""), directory);
  } catch {
    /* storage unavailable */
  }
}

function subjectOf(source: ExportSource): string {
  if (source.kind === "document") return source.document.name;
  return source.paths.length === 1 ? basename(source.paths[0]!) : tx`${source.paths.length} items`;
}

const withoutSelection = ({ ranges: _, ...document }: ExportDocument): ExportSource => ({ kind: "document", document });

function ExportDialog({ source }: { source: ExportSource }) {
  const root = useProject((s) => s.project?.root ?? null);
  const hasSelection = source.kind === "document" && !!source.document.ranges;
  const [scope, setScope] = useState<"selection" | "file">(hasSelection ? "selection" : "file");
  const [directory, setDirectory] = useState(() => initialDirectory(root));
  const [options, setOptions] = useState(loadOptions);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const out = resolveDirectory(directory, root);
  const browser = canOpenInBrowser();

  const change = (value: string) => {
    setError(null);
    setDirectory(value);
  };
  const browse = async () => {
    setBusy(true);
    setError(null);
    try {
      const picked = await choosePath({
        directory: true,
        title: tx("Select Output Directory"),
        defaultPath: out ?? undefined,
      });
      if (picked !== null) setDirectory(ipcPath(picked));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  const submit = async () => {
    if (busy || !out) return;
    setBusy(true);
    // A directory still to create has no kind.
    const kind = await call(commands.fsEntryKind(out)).catch(() => null);
    setBusy(false);
    if (kind === "file") {
      setError(tx("This is a file, not a directory"));
      return;
    }
    remember(root, out, options);
    close();
    void exportToHtml(source.kind === "document" && scope === "file" ? withoutSelection(source.document) : source, {
      out,
      lineNumbers: options.lineNumbers,
      openInBrowser: browser && options.openInBrowser,
    });
  };

  return (
    <Dialog
      open
      title="Export to HTML"
      onClose={close}
      width={520}
      buttons={[
        { label: "Export", role: "default", disabled: busy || !out || !!error, onClick: () => void submit() },
        { label: "Cancel", role: "cancel", onClick: close },
      ]}
    >
      <form
        className={styles.form}
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        {hasSelection ? (
          <RadioGroup
            aria-label="Export"
            value={scope}
            onChange={setScope}
            options={[
              { value: "selection", label: tx("Selected text") },
              { value: "file", label: tx`File '${subjectOf(source)}'` },
            ]}
          />
        ) : (
          <div className={styles.subject}>{subjectOf(source)}</div>
        )}
        <div className={styles.field}>
          <label htmlFor="export-html-directory">
            <T>Output directory:</T>
          </label>
          <div className={styles.directory}>
            <Input
              id="export-html-directory"
              data-autofocus
              mono
              value={directory}
              invalid={!!error || !out}
              aria-describedby="export-html-path"
              onChange={(e) => change(e.target.value)}
            />
            {isTauri() && (
              <IconButton
                icon="folder-open"
                title={tx("Browse for output directory")}
                disabled={busy}
                onClick={() => void browse()}
              />
            )}
          </div>
          <div id="export-html-path">
            {error ? (
              <div className={styles.error} role="alert">
                {error}
              </div>
            ) : (
              out && out !== directory.trim() && <div className={styles.path}>{out}</div>
            )}
          </div>
        </div>
        <div className={styles.options}>
          <Checkbox
            label="Show line numbers"
            checked={options.lineNumbers}
            onChange={(lineNumbers) => setOptions({ ...options, lineNumbers })}
          />
          {browser && (
            <Checkbox
              label="Open the result in the browser"
              checked={options.openInBrowser}
              onChange={(openInBrowser) => setOptions({ ...options, openInBrowser })}
            />
          )}
        </div>
      </form>
    </Dialog>
  );
}

export function ExportDialogHost() {
  const { source, seq } = useRequest();
  return source && <ExportDialog key={seq} source={source} />;
}
