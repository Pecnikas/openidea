import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { SessionSummary, VerifyReport } from "@/platform/ipc";
import { RemoteActivityView } from "./RemoteActivityView";

const session = (n: number, host: string, target = "ssh"): SessionSummary => ({
  session: n,
  file: `00000${n}.jsonl`,
  start: 1_800_000_000_000,
  target,
  host,
  project: "/p",
  window: "w",
  records: 2,
  sealed: true,
  open: false,
});
const line = (seq: number, kind: string, extra: object) =>
  JSON.stringify({ v: 1, seq, ts: 1_800_000_000_000, kind, src: "desktop", ...extra });

let sessions: SessionSummary[];
let verified: Array<number | null>;

beforeEach(() => {
  verified = [];
  sessions = [session(1, "u@a:22"), session(2, "u@b:22", "wsl")];
  mockIPC((cmd, args) => {
    if (cmd === "remote_audit_sessions") return sessions;
    if (cmd === "remote_audit_status") return { enabledNow: true, folder: "/data/remote-activity" };
    if (cmd === "remote_audit_records") {
      const n = (args as { session: number }).session;
      return [
        line(0, "start", { host: `host${n}`, target: "ssh" }),
        line(1, "invoke", { cmd: `cmd_${n}`, ok: true, ms: 1 }),
      ];
    }
    if (cmd === "remote_audit_verify") {
      const only = (args as { session: number | null }).session;
      verified.push(only);
      return [
        { session: 1, file: "000001.jsonl", ok: true, records: 2, sealed: true, inProgress: false, problem: null },
        {
          session: 2,
          file: "000002.jsonl",
          ok: false,
          records: 2,
          sealed: true,
          inProgress: false,
          problem: "line 2: prev mismatch",
        },
      ] satisfies VerifyReport[];
    }
  });
});

afterEach(() => {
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
    const bad = screen.getByText("#2: line 2: prev mismatch");
    expect(bad.className).toContain("error");
    expect(verified).toEqual([null]);
  });

  it("explains an empty log", async () => {
    sessions = [];
    render(<RemoteActivityView />);
    expect(await screen.findByText("No remote sessions recorded.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Open Remote Development settings" })).toBeTruthy();
  });
});
