import { beforeEach, describe, expect, it, vi } from "vitest";
import { Text } from "@codemirror/state";
import type { FileEntry } from "@/bindings";
import { fromBase64 } from "@/platform/base64";
import { IpcError } from "@/platform/ipc";
import { provideNotificationService } from "@/workbench/contributions";
import type { ask } from "@/workbench/messages";
import { cancelTask, useTasks } from "@/workbench/tasks";
import { exportToHtml, MAX_FILE_BYTES, type ExportOptions } from "../run";

type Node = { text: string; binary?: boolean; size?: number } | "dir";
const disk = vi.hoisted(() => ({
  nodes: new Map<string, unknown>(),
  ignored: new Set<string>(),
  excluded: new Set<string>(),
  trash: [] as string[],
  opened: [] as string[],
  beforeRead: null as null | ((path: string) => void | Promise<void>),
  beforeCreate: null as null | ((path: string) => void),
}));
const nodes = disk.nodes as Map<string, Node>;

vi.mock("@/platform/ipc", async (original) => {
  const module = await original<typeof import("@/platform/ipc")>();
  const files = disk.nodes as Map<string, Node>;
  const missing = (path: string) => new module.IpcError({ kind: "notFound", message: `${path} not found` });
  const under = (path: string, set: Set<string>) => [...set].some((d) => path === d || path.startsWith(`${d}/`));
  const mkdirs = (path: string) => {
    for (let i = path.indexOf("/", 1); i > 0; i = path.indexOf("/", i + 1)) files.set(path.slice(0, i), "dir");
  };
  const fake = {
    fsHasTrash: async () => true,
    fsEntryKind: async (path: string) => {
      const node = files.get(path);
      if (!node) throw missing(path);
      return node === "dir" ? "dir" : "file";
    },
    fsReadDir: async (dir: string) => {
      if (files.get(dir) !== "dir") throw missing(dir);
      return [...files]
        .filter(([path]) => path.slice(0, path.lastIndexOf("/")) === dir)
        .toSorted(([a], [b]) => a.localeCompare(b))
        .map(([path, node]) => ({
          name: path.slice(path.lastIndexOf("/") + 1),
          path,
          kind: node === "dir" ? "dir" : "file",
          ignored: under(path, disk.ignored) || under(path, disk.excluded),
          excluded: under(path, disk.excluded),
        })) as FileEntry[];
    },
    fsSameFile: async (a: string, b: string) => a === b,
    fsProbe: async (path: string) => {
      const node = files.get(path);
      if (!node || node === "dir") throw missing(path);
      return { size: node.size ?? node.text.length, binary: !!node.binary, tooLarge: false };
    },
    fsReadText: async (path: string) => {
      await disk.beforeRead?.(path);
      const node = files.get(path);
      if (!node || node === "dir") throw missing(path);
      return node.text;
    },
    fsCreateFileBytes: async (path: string, data: string) => {
      disk.beforeCreate?.(path);
      if (files.has(path)) throw new module.IpcError({ kind: "alreadyExists", message: `${path} already exists` });
      mkdirs(path);
      files.set(path, { text: new TextDecoder().decode(fromBase64(data)) });
      return null;
    },
    fsDeleteWithUndo: async (path: string) => {
      const node = files.get(path);
      files.delete(path);
      disk.trash.push(path);
      return { path, node };
    },
    fsUndoDelete: async (undo: { path: string; node: Node }) => {
      files.set(undo.path, undo.node);
      return [];
    },
    webUrl: async (path: string) => `http://localhost${path}`,
    webOpen: async (url: string) => {
      disk.opened.push(url);
      return null;
    },
  };
  return {
    ...module,
    isTauri: () => true,
    commands: { ...module.commands, ...fake },
    call: <T>(result: Promise<T>) => result,
  };
});

const answer = vi.hoisted(() => ({ button: "overwrite", asked: [] as string[] }));
vi.mock("@/workbench/messages", () => {
  const fakeAsk: typeof ask = async (request) => {
    answer.asked.push(request.title);
    return { button: answer.button, checked: false };
  };
  return {
    ask: fakeAsk,
    confirm: async (request: { title: string }) => {
      answer.asked.push(request.title);
      return answer.button === "overwrite";
    },
  };
});

const notified: { level: string; title: string; body?: unknown }[] = [];
const bodyText = () => {
  const text = (node: unknown): string =>
    typeof node === "string"
      ? node
      : Array.isArray(node)
        ? node.map(text).join("")
        : node && typeof node === "object" && "props" in node
          ? node.props && typeof node.props === "object" && "children" in node.props
            ? text(node.props.children)
            : "\n"
          : "";
  return text(notified.at(-1)?.body);
};

const OPTIONS: ExportOptions = { out: "/p/out", lineNumbers: false, openInBrowser: false };
const file = (path: string, text = path, extra: Partial<Exclude<Node, "dir">> = {}) => {
  for (let i = path.indexOf("/", 1); i > 0; i = path.indexOf("/", i + 1)) nodes.set(path.slice(0, i), "dir");
  nodes.set(path, { text, ...extra });
};
const pages = (out = "/p/out") =>
  [...nodes].filter(([p, n]) => p.startsWith(`${out}/`) && n !== "dir").map(([p]) => p.slice(out.length + 1));
const exportPaths = (paths: string[], options: Partial<ExportOptions> = {}) =>
  exportToHtml({ kind: "files", paths }, { ...OPTIONS, ...options });

beforeEach(() => {
  nodes.clear();
  disk.ignored.clear();
  disk.excluded.clear();
  disk.trash.length = disk.opened.length = answer.asked.length = notified.length = 0;
  disk.beforeRead = disk.beforeCreate = null;
  answer.button = "overwrite";
  useTasks.setState({ tasks: [] });
  provideNotificationService({ notify: (n) => void notified.push(n) });
});

describe("Export to HTML", () => {
  it("exports one file", async () => {
    file("/p/src/a.ts", "let a;");
    await exportPaths(["/p/src/a.ts"]);
    expect(pages()).toEqual(["a.ts.html"]);
    expect(notified.at(-1)).toMatchObject({ level: "info" });
    expect(bodyText()).toBe("Exported to /p/out/a.ts.html");
  });

  it("exports a directory with its subdirectories", async () => {
    file("/p/src/a.ts");
    file("/p/src/sub/deep/b.ts");
    await exportPaths(["/p/src"]);
    expect(pages().toSorted()).toEqual(["src/a.ts.html", "src/sub/deep/b.ts.html"]);
  });

  it("exports the selection of a document, also one that is no file", async () => {
    const doc = Text.of(["let a;", "let b;"]);
    const document = { path: "untitled:1/x", name: "a:b", virtual: true, doc, ranges: [{ from: 7, to: 10 }] };
    await exportToHtml({ kind: "document", document }, OPTIONS);
    expect(pages()).toEqual(["a_b.html"]);
    expect((nodes.get("/p/out/a_b.html") as { text: string }).text).toContain("<pre>\nlet</pre>");
  });

  it("skips ignored and excluded directories unless they are what was selected", async () => {
    file("/p/a.ts");
    file("/p/node_modules/x/i.js");
    file("/p/dist/d.js");
    file("/p/dist/node_modules/e.js");
    disk.excluded.add("/p/node_modules").add("/p/dist/node_modules");
    disk.ignored.add("/p/dist");
    await exportPaths(["/p"], { out: "/o" });
    expect(pages("/o")).toEqual(["p/a.ts.html"]);
    await exportPaths(["/p/dist"], { out: "/o2" });
    expect(pages("/o2")).toEqual(["dist/d.js.html"]);
  });

  it("skips binary and very large files and says so", async () => {
    file("/p/src/a.ts");
    file("/p/src/logo.png", "", { binary: true });
    file("/p/src/big.json", "{}", { size: MAX_FILE_BYTES + 1 });
    await exportPaths(["/p/src"]);
    expect(pages()).toEqual(["src/a.ts.html"]);
    expect(notified.at(-1)!.level).toBe("warning");
    expect(bodyText()).toContain("src/logo.png: Binary file");
    expect(bodyText()).toContain("src/big.json: Larger than 5 MB");
  });

  it("leaves out an output directory inside the exported one", async () => {
    file("/p/a.ts");
    await exportPaths(["/p"]);
    await exportPaths(["/p"]);
    expect(pages()).toEqual(["p/a.ts.html"]);
  });

  it("doesn't export its own pages when the output directory is the exported one", async () => {
    file("/p/src/a.ts");
    await exportPaths(["/p/src"], { out: "/p/src" });
    await exportPaths(["/p/src"], { out: "/p/src" });
    expect(pages("/p/src").toSorted()).toEqual(["a.ts", "src/a.ts.html"]);
  });

  it("asks before overwriting, once, and moves the old pages to the Trash", async () => {
    file("/p/src/a.ts");
    file("/p/src/b.ts");
    file("/p/src/c.ts");
    file("/p/out/src/a.ts.html", "old a");
    file("/p/out/src/b.ts.html", "old b");
    await exportPaths(["/p/src"]);
    expect(answer.asked).toEqual(["Files Already Exist"]);
    expect(disk.trash.toSorted()).toEqual(["/p/out/src/a.ts.html", "/p/out/src/b.ts.html"]);
    expect((nodes.get("/p/out/src/a.ts.html") as { text: string }).text).toContain("<!DOCTYPE html>");
  });

  it("keeps existing pages when told to skip them", async () => {
    file("/p/src/a.ts");
    file("/p/src/b.ts");
    file("/p/src/c.ts");
    file("/p/out/src/a.ts.html", "old");
    file("/p/out/src/b.ts.html", "old");
    answer.button = "skip";
    await exportPaths(["/p/src"]);
    expect(nodes.get("/p/out/src/a.ts.html")).toEqual({ text: "old" });
    expect(pages()).toContain("src/c.ts.html");
    expect(bodyText()).toContain("Existing files kept: 2");
  });

  it("writes nothing when the question is cancelled", async () => {
    file("/p/src/a.ts");
    file("/p/out/a.ts.html", "old");
    answer.button = "cancel";
    await exportPaths(["/p/src/a.ts"]);
    expect(answer.asked).toEqual(["File Already Exists"]);
    expect(nodes.get("/p/out/a.ts.html")).toEqual({ text: "old" });
    expect(notified).toEqual([]);
  });

  it("puts the old page back when the new one can't be written", async () => {
    file("/p/src/a.ts");
    file("/p/out/a.ts.html", "old");
    disk.beforeCreate = () => {
      throw new IpcError({ kind: "io", message: "disk full" });
    };
    await exportPaths(["/p/src/a.ts"]);
    expect(nodes.get("/p/out/a.ts.html")).toEqual({ text: "old" });
    expect(notified.at(-1)!.level).toBe("error");
    expect(bodyText()).toContain("disk full");
  });

  it("never replaces a file that appeared during the export", async () => {
    file("/p/src/a.ts");
    disk.beforeRead = () => file("/p/out/a.ts.html", "someone else's");
    await exportPaths(["/p/src/a.ts"]);
    expect(nodes.get("/p/out/a.ts.html")).toEqual({ text: "someone else's" });
    expect(bodyText()).toContain("already exists");
  });

  it("shows progress and stops when cancelled", async () => {
    for (let i = 0; i < 20; i++) file(`/p/src/f${String(i).padStart(2, "0")}.ts`);
    const seen: (number | null)[] = [];
    const stop = useTasks.subscribe((s) => s.tasks[0] && seen.push(s.tasks[0].fraction));
    disk.beforeRead = (path) => {
      if (path.endsWith("f10.ts")) cancelTask(useTasks.getState().tasks[0]!.id);
    };
    await exportPaths(["/p/src"], { openInBrowser: true });
    stop();
    expect(seen.some((f) => f !== null && f > 0 && f < 1)).toBe(true);
    const count = pages().length;
    expect(count).toBeGreaterThan(0);
    expect(count).toBeLessThan(20);
    expect(notified.at(-1)!.title).toBe("Export to HTML cancelled");
    expect(bodyText()).toContain(`Exported ${count} files`);
    expect(disk.opened).toEqual([]);
    expect(useTasks.getState().tasks).toEqual([]);
  });

  it("opens the first page in the browser", async () => {
    file("/p/src/a.ts");
    file("/p/src/b.ts");
    await exportPaths(["/p/src"], { openInBrowser: true });
    expect(disk.opened).toEqual(["http://localhost/p/out/src/a.ts.html"]);
  });
});
