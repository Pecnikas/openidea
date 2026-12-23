import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/platform/ipc", async (original) => {
  const real = await original<typeof import("@/platform/ipc")>();
  const empty = () => Promise.resolve({ status: "ok" as const, data: [] });
  return {
    ...real,
    commands: {
      ...real.commands,
      vcsLog: empty,
      vcsBranches: empty,
      vcsBranchInfo: () => Promise.resolve({ status: "ok", data: { upstream: null } }),
      vcsConfigGet: () => Promise.resolve({ status: "ok", data: null }),
    },
  };
});

import { commands } from "@/platform/ipc";
import { gitTabs } from "../gitTabs";
import { LogScope } from "../LogScope";
import { DEFAULT_LOG_OPTIONS, useLogOptions } from "../logOptions";
import {
  closeLogTab,
  emptyFilters,
  goToRef,
  installGitLog,
  openLogTab,
  recentLogFilters,
  reloadLog,
  selectGitTab,
  setLogBranches,
  setLogFilters,
  updateLogOptions,
  useGitLog,
} from "../logStore";
import { useVcs } from "../store";

beforeEach(() => {
  localStorage.clear();
  sessionStorage.clear();
  useVcs.setState({ root: "/repo", repo: "/repo", roots: ["/repo"] });
  useGitLog.setState({
    shownLog: "log",
    tab: "log",
    logTabs: [],
    commits: [],
    filters: emptyFilters(),
    selection: [],
    selected: null,
    done: true,
    generation: useGitLog.getState().generation + 1,
  });
  useLogOptions.setState({ ...DEFAULT_LOG_OPTIONS });
});

afterEach(async () => {
  for (const tab of useGitLog.getState().logTabs) closeLogTab(tab.id);
  await reloadLog();
});

function Probe({ name }: { name: string }) {
  const text = useGitLog((s) => s.filters.text);
  const longEdges = useLogOptions((s) => s.longEdges);
  return (
    <button
      onClick={() => setLogFilters({ text: `${name} edited` })}
    >{`${name}: ${text} / long edges ${longEdges}`}</button>
  );
}

describe("independent log views", () => {
  it("shows only affected changes in new history tabs and keeps the choice when reused", () => {
    const file = openLogTab("history", "/repo/src/a.ts");
    expect(useLogOptions.getState().showOnlyAffected).toBe(true);
    updateLogOptions({ showOnlyAffected: false });

    openLogTab("history", "/repo/src");
    expect(useLogOptions.getState().showOnlyAffected).toBe(true);
    selectGitTab("log");
    expect(useLogOptions.getState().showOnlyAffected).toBe(false);

    expect(openLogTab("history", "/repo/src/a.ts")).toBe(file);
    expect(useLogOptions.getState().showOnlyAffected).toBe(false);
  });

  it("keeps both scopes visible and activates the target before applying an edit", async () => {
    setLogFilters({ text: "main" });
    const other = openLogTab("log", "Other");
    setLogFilters({ text: "other" });
    updateLogOptions({ longEdges: true });
    selectGitTab("log");
    render(
      <>
        <LogScope id="log">
          <Probe name="main" />
        </LogScope>
        <LogScope id={other}>
          <Probe name="other" />
        </LogScope>
      </>,
    );
    expect(screen.getByText("main: main / long edges false")).toBeInTheDocument();
    expect(screen.getByText("other: other / long edges true")).toBeInTheDocument();
    const button = screen.getByText("other: other / long edges true");
    await act(async () => {
      fireEvent.pointerDown(button);
      fireEvent.click(button);
    });
    expect(useGitLog.getState().shownLog).toBe(other);
    expect(screen.getByText("main: main / long edges false")).toBeInTheDocument();
    expect(screen.getByText("other: other edited / long edges true")).toBeInTheDocument();
  });

  it("restores each tab's filters and options after leaving and reopening the project", async () => {
    const off = installGitLog();
    setLogFilters({ text: "main" });
    const other = openLogTab("log", "Other");
    setLogFilters({ paths: ["/repo/src"], branches: ["feature/.*"] });
    useGitLog.setState({
      fragments: {
        expanded: new Set(["/repo\0expanded"]),
        collapsed: new Set(["/repo\0collapsed"]),
        merges: new Set(["/repo\0merge"]),
      },
      selected: "/repo\0expanded",
      selection: ["/repo\0expanded"],
    });
    updateLogOptions({ longEdges: true, diffLocation: "bottom" });
    selectGitTab("log");
    expect(useLogOptions.getState()).toMatchObject({ longEdges: false, diffLocation: "bottom" });
    await reloadLog();
    useVcs.setState({ root: "/another", repo: "/another", roots: ["/another"] });
    useVcs.setState({ root: "/repo", repo: "/repo", roots: ["/repo"] });
    expect(useGitLog.getState().filters.text).toBe("main");
    expect(useGitLog.getState().fragments.expanded.size).toBe(0);
    selectGitTab(other);
    expect(useGitLog.getState().filters).toMatchObject({ paths: ["/repo/src"], branches: ["feature/.*"] });
    expect(useLogOptions.getState()).toMatchObject({ longEdges: true, diffLocation: "bottom" });
    expect([...useGitLog.getState().fragments.expanded]).toEqual(["/repo\0expanded"]);
    expect([...useGitLog.getState().fragments.collapsed]).toEqual(["/repo\0collapsed"]);
    expect([...useGitLog.getState().fragments.merges]).toEqual(["/repo\0merge"]);
    expect(useGitLog.getState().selection).toEqual(["/repo\0expanded"]);
    off();
  });

  it("remembers branch-only filters and clears a range when a named branch replaces it", async () => {
    setLogBranches(["main..feature"]);
    await reloadLog();
    expect(useGitLog.getState().filters).toMatchObject({ range: "main..feature", branches: [] });
    setLogFilters({ branches: ["main"] });
    await reloadLog();
    expect(useGitLog.getState().filters.range).toBeNull();
    setLogBranches(["feature"]);
    await reloadLog();
    expect(recentLogFilters()).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ branches: ["main"] }),
        expect.objectContaining({ range: "main..feature" }),
      ]),
    );
  });
});

describe("history tabs and the Paths filter", () => {
  const label = (id: string) =>
    gitTabs({
      modal: false,
      combine: false,
      shelfCount: 0,
      stashCount: 0,
      tab: "log",
      logTabs: useGitLog.getState().logTabs,
    }).find((t) => t.id === id)?.label;
  // What the filter bar sends for the chosen paths.
  const choosePaths = (...paths: string[]) => setLogFilters({ path: null, paths, repositories: [] });

  it("names the repository once its path is cleared, and Show History opens the path's history again", () => {
    const tab = openLogTab("history", "/repo/perf");
    expect(label(tab)).toBe("History: perf");
    choosePaths();
    expect(label(tab)).toBe("History: repo");

    const again = openLogTab("history", "/repo/perf");
    expect(again).not.toBe(tab);
    expect(label(again)).toBe("History: perf");
    expect(useGitLog.getState().filters.path).toBe("/repo/perf");
    // The cleared tab shows what Show History shows for the repository.
    expect(openLogTab("history", "/repo")).toBe(tab);
  });

  it("follows the path to another one and back", () => {
    const tab = openLogTab("history", "/repo/perf");
    choosePaths("/repo/src");
    expect(label(tab)).toBe("History: src");
    selectGitTab("log");
    expect(openLogTab("history", "/repo/src")).toBe(tab);
    choosePaths();
    choosePaths("/repo/perf");
    expect(label(tab)).toBe("History: perf");
    selectGitTab("log");
    expect(openLogTab("history", "/repo/perf")).toBe(tab);
  });

  it("names every path when several are chosen and is no longer the history of one", () => {
    const tab = openLogTab("history", "/repo/perf");
    choosePaths("/repo/perf", "/repo/src");
    expect(label(tab)).toBe("History: perf, src");
    for (const path of ["/repo/perf", "/repo"]) expect(openLogTab("history", path)).not.toBe(tab);
  });

  it("keeps its name when other filters change, and leaves other tabs alone", () => {
    const other = openLogTab("history", "/repo/src");
    const tab = openLogTab("history", "/repo/perf");
    setLogFilters({ text: "fix" });
    setLogBranches(["main"]);
    expect(label(tab)).toBe("History: perf");
    choosePaths();
    expect(label(other)).toBe("History: src");
  });

  it("names its own repository in a project of several", () => {
    useVcs.setState({ root: "/repo", repo: "/repo", roots: ["/repo", "/repo/libs/core"] });
    const tab = openLogTab("history", "/repo/libs/core/perf");
    choosePaths();
    expect(label(tab)).toBe("History: core");
  });

  it("follows Go to Hash clearing the filters that hide the commit", async () => {
    const commit = { id: "abc", shortId: "abc", parents: [], refs: [], author: "", email: "", summary: "", timeMs: 0 };
    const log = vi
      .spyOn(commands, "vcsLog")
      .mockImplementation((_repo, query) =>
        Promise.resolve({ status: "ok", data: query.path ? [] : [commit] } as never),
      );
    try {
      const tab = openLogTab("history", "/repo/perf");
      await reloadLog();
      expect(await goToRef("abc")).toBe(true);
      expect(label(tab)).toBe("History: repo");
    } finally {
      log.mockRestore();
    }
  });

  it("restores the name, also of a tab cleared before names followed the filter", async () => {
    const off = installGitLog();
    const reopen = () => {
      useVcs.setState({ root: "/another", repo: "/another", roots: ["/another"] });
      useVcs.setState({ root: "/repo", repo: "/repo", roots: ["/repo"] });
    };
    const cleared = openLogTab("history", "/repo/perf");
    choosePaths();
    const several = openLogTab("history", "/repo/perf");
    choosePaths("/repo/perf", "/repo/src");
    const kept = openLogTab("history", "/repo/docs");
    await reloadLog();
    reopen();
    expect([cleared, several, kept].map(label)).toEqual(["History: repo", "History: perf, src", "History: docs"]);

    // The session as an earlier version saved it: the cleared tab still has its first path.
    useVcs.setState({ root: "/another", repo: "/another", roots: ["/another"] });
    const key = "openidea.vcs.logSession.v1:/repo";
    const session = JSON.parse(localStorage.getItem(key)!) as { tabs: { id: string; target: string }[] };
    session.tabs.find((t) => t.id === cleared)!.target = "/repo/perf";
    localStorage.setItem(key, JSON.stringify(session));
    useVcs.setState({ root: "/repo", repo: "/repo", roots: ["/repo"] });
    expect(label(cleared)).toBe("History: repo");
    off();
  });
});
