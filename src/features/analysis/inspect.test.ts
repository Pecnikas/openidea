import { afterEach, expect, it, vi } from "vitest";
import type { Diagnostic, InspectEvent, Settings } from "@/platform/ipc";
import { useProject } from "@/platform/project";
import {
  installInspectionProfileSync,
  rerunInspection,
  resetInspection,
  runInspection,
  useInspection,
  type NamedInspection,
} from "./inspect";

const mock = vi.hoisted(() => ({
  channel: null as null | { onmessage: (event: InspectEvent) => void },
  scopes: [] as unknown[],
  servers: [] as unknown[],
  active: "/p/a.ts",
}));
vi.mock("@/editor/api", async (original) => ({
  ...(await original<object>()),
  activeEditor: () => ({ ctx: { path: mock.active, virtual: false } }),
}));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage = () => {};
  },
}));
vi.mock("@/platform/ipc", async (original) => ({
  ...(await original<object>()),
  isTauri: () => true,
  call: (value: unknown) => value,
  commands: {
    inspectCode: (_id: unknown, scope: unknown, server: unknown, channel: typeof mock.channel) => {
      mock.scopes.push(scope);
      mock.servers.push(server);
      mock.channel = channel;
      return Promise.resolve();
    },
    cancelRequest: () => Promise.resolve(),
  },
}));
vi.mock("@/workbench/contributions", () => ({
  toolWindowService: () => ({ show: () => {} }),
  notifications: () => ({ notify: () => {} }),
}));

const diagnostic: Diagnostic = {
  range: { start: { line: 0, col: 0 }, end: { line: 0, col: 1 } },
  severity: "error",
  source: "ts",
  server: "typescript-language-server",
  code: "2322",
  message: "Wrong type",
  unnecessary: false,
  deprecated: false,
};
function profile(override: object) {
  useProject.setState({ settings: { inspections: { default: { "lsp:typescript-language-server": override } } } });
}
function file(path = "/p/a.ts") {
  mock.channel!.onmessage({ type: "file", done: 1, file: { path, relPath: path.slice(3), diagnostics: [diagnostic] } });
}
function done() {
  mock.channel!.onmessage({ type: "done", summary: { problems: 1 } } as InspectEvent);
}
afterEach(() => {
  resetInspection();
  vi.useRealTimers();
});

it("reprojects completed results, counts and original severities without rerunning", async () => {
  const dispose = installInspectionProfileSync();
  try {
    profile({});
    await runInspection({ kind: "project", directory: "" }, "default");
    file();
    done();
    const excluded = new Set(["excluded"]);
    useInspection.setState({ excluded });
    profile({ severity: "warning" });
    expect(useInspection.getState().files.get("/p/a.ts")!.diagnostics[0]!.severity).toBe("warning");
    profile({ enabled: false });
    expect(useInspection.getState().files.size).toBe(0);
    expect(useInspection.getState().summary!.problems).toBe(0);
    profile({});
    expect(useInspection.getState().files.get("/p/a.ts")!.diagnostics[0]!.severity).toBe("error");
    expect(useInspection.getState().summary!.problems).toBe(1);
    expect(useInspection.getState().excluded).toBe(excluded);
    resetInspection();
    expect(useInspection.getState().rawFiles.size).toBe(0);
  } finally {
    dispose();
  }
});

it("retains initially disabled diagnostics and uses edits made during streaming", async () => {
  vi.useFakeTimers();
  const dispose = installInspectionProfileSync();
  try {
    profile({ enabled: false });
    await runInspection({ kind: "project", directory: "" }, "default");
    file();
    vi.advanceTimersByTime(150);
    expect(useInspection.getState().files.size).toBe(0);
    profile({ severity: "warning" });
    expect(useInspection.getState().files.size).toBe(1);
    file("/p/b.ts");
    done();
    expect([...useInspection.getState().files.values()].map((f) => f.diagnostics[0]!.severity)).toEqual([
      "warning",
      "warning",
    ]);
    expect(useInspection.getState().summary!.problems).toBe(2);
  } finally {
    dispose();
  }
});

it("reruns the file the results are for, not the file now active", async () => {
  mock.scopes = [];
  mock.active = "/p/a.ts";
  await runInspection({ kind: "file", directory: "" }, "default");
  mock.active = "/p/b.ts";
  rerunInspection();
  await vi.waitFor(() => expect(mock.scopes).toHaveLength(2));
  expect(mock.scopes).toEqual([
    { kind: "files", paths: ["/p/a.ts"] },
    { kind: "files", paths: ["/p/a.ts"] },
  ]);
  expect(useInspection.getState().scopeLabel).toBe("File /p/a.ts");
});

it("starts every run with groups at the default depth", async () => {
  useInspection.setState({ expandAll: false, toggled: new Map([["kind\u0000ts(2322)", true]]) });
  await runInspection({ kind: "project", directory: "" }, "default");
  expect(useInspection.getState().expandAll).toBeNull();
  expect(useInspection.getState().toggled.size).toBe(0);
});

const server = "typescript-language-server";
const byCode = { id: `lsp:${server}:2322`, server, code: "2322", label: `${server} 2322` };
const byServer = { id: `lsp:${server}`, server, label: server };
const project = { kind: "project", directory: "" } as const;
const mixed = [
  diagnostic,
  { ...diagnostic, code: "6133", message: "Unused" },
  { ...diagnostic, server: "eslint", message: "Another server's 2322" },
];
function mixedFile() {
  mock.channel!.onmessage({
    type: "file",
    done: 1,
    file: { path: "/p/a.ts", relPath: "a.ts", diagnostics: mixed },
  });
}
const messages = () => [...useInspection.getState().files.values()].flatMap((f) => f.diagnostics.map((d) => d.message));

it("keeps only the problems of the inspection run by name, and counts those", async () => {
  mock.servers = [];
  profile({});
  await runInspection(project, "default", byCode);
  mixedFile();
  done();
  expect(mock.servers).toEqual([server]);
  expect(messages()).toEqual(["Wrong type"]);
  expect(useInspection.getState().summary!.problems).toBe(1);
  await runInspection(project, "default", byServer);
  mixedFile();
  done();
  expect(messages()).toEqual(["Wrong type", "Unused"]);
  expect(useInspection.getState().summary!.problems).toBe(2);
});

it("runs an inspection by name that is off in the profile, at the profile's severity", async () => {
  const dispose = installInspectionProfileSync();
  try {
    // Turning a server off in Settings also turns off each of its codes.
    const overrides = {
      [`lsp:${server}`]: { enabled: false },
      [`lsp:${server}:2322`]: { enabled: false, severity: "warning" },
    };
    const settings = { inspections: { default: overrides } } as Partial<Settings> as Settings;
    const before = JSON.stringify(settings);
    useProject.setState({ settings });
    const run = async (inspection: NamedInspection, count: number) => {
      await runInspection(project, "default", inspection);
      mixedFile();
      done();
      expect(messages()).toHaveLength(count);
      expect(useInspection.getState().files.get("/p/a.ts")!.diagnostics[0]!.severity).toBe("warning");
    };
    await run(byCode, 1);
    await run(byServer, 2);
    expect(JSON.stringify(useProject.getState().settings)).toBe(before);
    // Edits to the profile re-grade the results but don't hide them.
    profile({ enabled: false, severity: "info" });
    expect(messages()).toHaveLength(2);
  } finally {
    dispose();
  }
});

it("leaves codes switched off one by one out of a run of their server", async () => {
  const settings = { inspections: { default: { [`lsp:${server}:6133`]: { enabled: false } } } };
  useProject.setState({ settings: settings as Partial<Settings> as Settings });
  await runInspection(project, "default", byServer);
  mixedFile();
  done();
  expect(messages()).toEqual(["Wrong type"]);
});

it("reruns the chosen inspection; Inspect Code afterwards runs the whole profile", async () => {
  mock.servers = [];
  mock.scopes = [];
  profile({});
  await runInspection(project, "default", byCode);
  rerunInspection();
  await vi.waitFor(() => expect(mock.servers).toHaveLength(2));
  mixedFile();
  done();
  expect(messages()).toEqual(["Wrong type"]);
  await runInspection(project);
  mixedFile();
  done();
  expect(mock.servers).toEqual([server, server, null]);
  expect(mock.scopes).toEqual([{ kind: "project" }, { kind: "project" }, { kind: "project" }]);
  expect(messages()).toHaveLength(3);
  expect(useInspection.getState().inspection).toBeNull();
});
