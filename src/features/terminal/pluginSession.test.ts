/**
 * Plugin terminals (`terminal.pluginSession`): opening an operation again shows its running
 * session where the user put it, the tool window or the editor area, instead of spawning again.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { executeActionOrThrow } from "@/platform/actions";
import { clearContext, setContext } from "@/platform/context";
import type { EditorInput } from "@/workbench/contributions";
import { moveEditorToTerminal, moveTerminalToEditor } from "./cli";
import { cliSession, disposeAllClis, disposeCli } from "./cliSessions";
import { activate } from "./index";
import { getSession, newTab, unbindTerminals, useTerminals } from "./store";

const ipc = vi.hoisted(() => ({
  call: vi.fn(async (v: unknown) => v),
  commands: { fsReadDir: vi.fn(), fsEntryKind: vi.fn(), termKill: vi.fn(), termResize: vi.fn(), termWrite: vi.fn() },
}));
const editor = vi.hoisted(() => {
  const tabs: { input: EditorInput; title: string }[] = [];
  return {
    tabs,
    onClose: (_key: string) => {},
    openTabs: () => tabs,
    openInput: vi.fn(async (input: EditorInput, _options?: unknown) => {
      if (!tabs.some((t) => t.input.key === input.key)) tabs.push({ input, title: "" });
    }),
    closeInput: async (key: string) => {
      tabs.splice(
        tabs.findIndex((t) => t.input.key === key),
        1,
      );
      editor.onClose(key);
      return true;
    },
  };
});
const toolWindows = vi.hoisted(() => ({ hide: vi.fn(), show: vi.fn(), isVisible: () => true }));

vi.mock("@/platform/ipc", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  call: ipc.call,
  commands: ipc.commands,
  isTauri: () => true,
}));
vi.mock("@tauri-apps/api/core", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  Channel: class {
    onmessage: ((chunk: string) => void) | null = null;
  },
}));
vi.mock("@/workbench/contributions", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  editorService: () => editor,
  maybeEditorService: () => editor,
  toolWindowService: () => toolWindows,
}));

let deactivate: () => void;
beforeEach(() => {
  setContext("projectOpen", true);
  editor.onClose = (key) => disposeCli(key);
  deactivate = activate();
});
afterEach(() => {
  disposeAllClis();
  unbindTerminals();
  deactivate();
  editor.tabs.length = 0;
  clearContext("projectOpen");
  vi.clearAllMocks();
});

let ptys = 0;
const spawn = vi.fn(async () => ({ id: ++ptys, title: "agent" }));
const onExit = vi.fn();
const open = (operation: string) =>
  executeActionOrThrow("terminal.pluginSession", {
    kind: "terminal",
    operation,
    title: "Agent",
    program: "/approved/agent",
    cwd: "/repo",
    spawn,
    onExit,
  });
const terminals = () => useTerminals.getState();

describe("reopening a plugin terminal", () => {
  it("focuses the session in the editor tab it was moved to", async () => {
    await open("moved");
    const session = getSession(terminals().tabs[0]!.session)!;
    await moveTerminalToEditor();
    const { input } = editor.tabs[0]!;
    editor.openInput.mockClear();
    toolWindows.show.mockClear();

    await open("moved");
    expect(spawn).toHaveBeenCalledTimes(1);
    expect(editor.openInput).toHaveBeenCalledExactlyOnceWith(input, { focus: true });
    expect(cliSession(input.key)).toBe(session);
    expect(terminals().tabs).toEqual([]);
    // The tool window stays as the user left it.
    expect(toolWindows.show).not.toHaveBeenCalled();
  });

  it("selects the session's tab after it moved back to the tool window", async () => {
    await open("returned");
    await moveTerminalToEditor();
    await moveEditorToTerminal(editor.tabs[0]!.input.key);
    const tab = terminals().tabs[0]!;
    newTab("/repo");
    editor.openInput.mockClear();

    await open("returned");
    expect(spawn).toHaveBeenCalledTimes(1);
    expect(terminals().activeTab).toBe(tab.id);
    expect(editor.openInput).not.toHaveBeenCalled();
    expect(toolWindows.show).toHaveBeenLastCalledWith("terminal", true);
  });

  it("starts again once the moved session was closed or exited", async () => {
    await open("ended");
    await moveTerminalToEditor();
    await editor.closeInput(editor.tabs[0]!.input.key);
    expect(onExit).toHaveBeenLastCalledWith(null, true);

    await open("ended");
    expect(spawn).toHaveBeenCalledTimes(2);
    await moveTerminalToEditor();
    await cliSession(editor.tabs[0]!.input.key)!.exited(0);
    expect(onExit).toHaveBeenLastCalledWith(0, false);

    // The finished output stays in its editor tab; the new session opens in the tool window.
    await open("ended");
    expect(spawn).toHaveBeenCalledTimes(3);
    expect(terminals().tabs).toHaveLength(1);
  });

  it("starts again after a project switch dropped the moved session without ending it", async () => {
    await open("dropped");
    await moveTerminalToEditor();
    disposeAllClis(false);
    editor.tabs.length = 0;

    await open("dropped");
    expect(spawn).toHaveBeenCalledTimes(2);
  });
});
