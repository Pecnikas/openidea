/** Export to HTML…: the selection, a file, or the files and directories selected in the Project view. */
import { activeEditor } from "@/editor/api";
import { registerActions } from "@/platform/actions";
import { getContext } from "@/platform/context";
import { basename } from "@/platform/project";
import { isVirtualUri } from "@/platform/virtualDocs";
import {
  projectViewContextLead,
  projectViewSelection,
  registerMenuGroup,
  registerOverlay,
} from "@/workbench/contributions";
import { ExportDialogHost, openExportDialog } from "./ExportDialog";
import type { ExportSource } from "./run";

const ACTION = "file.exportToHtml";

function pathsOf(arg: unknown): string[] {
  const paths = (arg as { paths?: unknown } | null | undefined)?.paths;
  return Array.isArray(paths) ? paths.filter((p): p is string => typeof p === "string") : [];
}

function editorSource(): ExportSource | null {
  const editor = activeEditor();
  if (!editor) return null;
  const { path, virtual } = editor.ctx;
  const { doc, selection } = editor.view.state;
  const ranges = selection.ranges.filter((r) => !r.empty).map(({ from, to }) => ({ from, to }));
  return {
    kind: "document",
    document: {
      path,
      name: basename(path),
      virtual: !!virtual || isVirtualUri(path),
      doc,
      ranges: ranges.length ? ranges : undefined,
    },
  };
}

/** The menu's files, else what the user works in: the Project view's selection or the editor. */
function currentSource(arg: unknown): ExportSource | null {
  let paths = pathsOf(arg);
  if (!paths.length && (getContext().projectViewFocus || projectViewContextLead())) paths = projectViewSelection();
  return paths.length ? { kind: "files", paths } : editorSource();
}

export function activate(): () => void {
  const disposers = [
    registerOverlay({ id: "export-html", component: ExportDialogHost }),
    registerMenuGroup({
      id: "export-html",
      menus: ["projectView"],
      order: 200,
      items: (_menu, { paths }) => (paths.length ? [{ kind: "action", action: ACTION, arg: { paths } }] : []),
    }),
    registerActions([
      {
        id: ACTION,
        title: "Export to HTML…",
        category: "File",
        keywords: ["html", "export", "syntax", "colors", "web page"],
        enabled: ({ arg }) => currentSource(arg) !== null,
        run: ({ arg }) => {
          const source = currentSource(arg);
          if (source) openExportDialog(source);
        },
      },
    ]),
  ];
  return () => disposers.reverse().forEach((d) => d());
}
