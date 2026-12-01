import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { SessionSummary, VerifyReport } from "@/platform/ipc";
import { executeAction, getAction, isActionEnabled } from "@/platform/actions";
import { setLocale } from "@/platform/i18n";
import { activate } from "./index";
import { RemoteActivityView } from "./RemoteActivityView";

const session = (n: number, host: string, target = "ssh"): SessionSummary => ({
  session: n,
  start: 1_800_000_000_000,
  target,
  host,
  project: "/p",
  records: 2,
  sealed: true,
});
const line = (seq: number, kind: string, extra: object) =>
  JSON.stringify({ v: 1, seq, ts: 1_800_000_000_000, kind, src: "desktop", ...extra });

let sessions: SessionSummary[];
let verified: Array<number | null>;
let lines: Record<number, string[]> | null;
let verifyGate: Promise<void> | null;
let deactivate: () => void;

beforeEach(() => {
  deactivate = activate();
  verified = [];
  lines = null;
  verifyGate = null;
  sessions = [session(1, "u@a:22"), session(2, "u@b:22", "wsl")];
  mockIPC((cmd, args) => {
    if (cmd === "remote_audit_sessions") return sessions;
    if (cmd === "remote_audit_status") return { enabledNow: true, folder: "/data/remote-activity" };
    if (cmd === "remote_audit_records") {
      const n = (args as { session: number }).session;
      if (lines) return lines[n];
      return [
        line(0, "start", { host: `host${n}`, target: "ssh" }),
        line(1, "invoke", { cmd: `cmd_${n}`, ok: true, ms: 1 }),
      ];
    }
    if (cmd === "remote_audit_verify") {
      const only = (args as { session: number | null }).session;
      verified.push(only);
      const reports = [
        { session: 1, file: "000001.jsonl", ok: true, records: 2, sealed: true, inProgress: false, problem: null },
        {
          session: 2,
          file: "000002.jsonl",
          ok: false,
          records: 2,
          sealed: true,
          inProgress: false,
          problem: { code: "chainBreak", line: 2, session: null, expected: null, found: null, detail: null },
        },
      ] satisfies VerifyReport[];
      return verifyGate ? verifyGate.then(() => reports) : reports;
    }
  });
});

afterEach(async () => {
  deactivate();
  await setLocale("en");
  cleanup();
  clearMocks();
});

describe("RemoteActivityView", () => {
  it("lists the records of all sessions and the folder, with the WSL note", async () => {
    render(<RemoteActivityView />);
    expect(await screen.findByText("cmd_2")).toBeTruthy();
    expect(screen.getByText("cmd_1")).toBeTruthy();
    expect(screen.getByText("/data/remote-activity")).toBeTruthy();
    expect(screen.getByText(/only the hash chain protects/)).toBeTruthy();
  });

  it("filters by kind", async () => {
    render(<RemoteActivityView />);
    await screen.findByText("cmd_1");
    fireEvent.click(screen.getByRole("button", { name: "Kind" }));
    fireEvent.click(await screen.findByRole("option", { name: "start" }));
    await waitFor(() => expect(screen.queryByText("cmd_1")).toBeNull());
  });

  it("verifies all sessions and marks the failing one", async () => {
    render(<RemoteActivityView />);
    await screen.findByText("cmd_1");
    fireEvent.click(screen.getByRole("button", { name: "Verify" }));
    expect(await screen.findByText("#1: OK, 2 records, sealed")).toBeTruthy();
    const bad = screen.getByText("#2: Line 2 does not follow the line before it: that one was edited or removed");
    expect(bad.className).toContain("error");
    expect(verified).toEqual([null]);
  });

  it("verifies only the selected sessions and drops the reports when the filter changes", async () => {
    render(<RemoteActivityView />);
    await screen.findByText("cmd_1");
    fireEvent.click(screen.getByRole("button", { name: "Host" }));
    fireEvent.click(await screen.findByRole("option", { name: "u@a:22" }));
    await waitFor(() => expect(screen.queryByText("cmd_2")).toBeNull());
    fireEvent.click(screen.getByRole("button", { name: "Verify" }));
    expect(await screen.findByText("#1: OK, 2 records, sealed")).toBeTruthy();
    expect(screen.queryByText(/^#2:/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Host" }));
    fireEvent.click(await screen.findByRole("option", { name: "All hosts" }));
    await waitFor(() => expect(screen.queryByText("#1: OK, 2 records, sealed")).toBeNull());
  });

  it("ignores a verify that finishes after the selection changed", async () => {
    let release = () => {};
    verifyGate = new Promise((r) => (release = r));
    render(<RemoteActivityView />);
    await screen.findByText("cmd_1");
    fireEvent.click(screen.getByRole("button", { name: "Verify" }));
    fireEvent.click(screen.getByRole("button", { name: "Host" }));
    fireEvent.click(await screen.findByRole("option", { name: "u@a:22" }));
    await waitFor(() => expect(screen.queryByText("cmd_2")).toBeNull());
    release();
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.queryByText(/^#1: OK/)).toBeNull();
  });

  it("keeps the newest rows of all sessions by time, not by session number", async () => {
    const many = (n: number, ts: number, tag: string) =>
      Array.from({ length: n }, (_, i) =>
        JSON.stringify({ v: 1, seq: i, ts: ts + i, kind: "invoke", src: "desktop", cmd: `${tag}_${i}`, ok: true }),
      );
    lines = { 1: many(3000, 2_000_000, "later"), 2: many(3000, 1_000_000, "earlier") };
    render(<RemoteActivityView />);
    expect(await screen.findByText("later_2999")).toBeTruthy();
    expect(screen.queryByText("earlier_0")).toBeNull();
    expect(screen.getByText("Showing the newest 5,000 records.")).toBeTruthy();
    expect(screen.getByText("5000")).toBeTruthy();
  });

  it("shows the state of each session in its label", async () => {
    sessions[1] = { ...sessions[1]!, sealed: false, records: 1 };
    render(<RemoteActivityView />);
    await screen.findByText("cmd_1");
    fireEvent.click(screen.getByRole("button", { name: "Session" }));
    expect(await screen.findByRole("option", { name: /#2 · .* · u@b:22 · 1 record · not sealed/ })).toBeTruthy();
    expect(screen.getByRole("option", { name: /#1 · .* · u@a:22 · 2 records · sealed/ })).toBeTruthy();
  });

  it("runs Verify and Refresh as actions while the view is open", async () => {
    expect(getAction("remoteActivity.verify")).toBeDefined();
    expect(isActionEnabled(getAction("remoteActivity.verify")!)).toBe(false);
    render(<RemoteActivityView />);
    await screen.findByText("cmd_1");
    expect(isActionEnabled(getAction("remoteActivity.verify")!)).toBe(true);
    await executeAction("remoteActivity.verify");
    expect(await screen.findByText("#1: OK, 2 records, sealed")).toBeTruthy();
    sessions = [session(1, "u@a:22")];
    await executeAction("remoteActivity.refresh");
    await waitFor(() => expect(screen.queryByText("cmd_2")).toBeNull());
    cleanup();
    expect(isActionEnabled(getAction("remoteActivity.refresh")!)).toBe(false);
  });

  it("explains an empty log", async () => {
    sessions = [];
    render(<RemoteActivityView />);
    expect(await screen.findByText("No remote sessions recorded.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Open Remote Development settings" })).toBeTruthy();
  });
});
