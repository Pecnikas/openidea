import { beforeEach, expect, it, vi } from "vitest";
import { IpcError } from "@/platform/ipc";
import { useProject } from "@/platform/project";
import { useRemote } from "@/platform/remote";

const mocks = vi.hoisted(() => ({ open: vi.fn(), notify: vi.fn(), requirements: vi.fn(), ask: vi.fn() }));
vi.mock("@/platform/ipc", async (orig) => ({
  ...(await orig<typeof import("@/platform/ipc")>()),
  commands: { devcontainerRequirements: mocks.requirements },
}));
vi.mock("@/workbench/messages", () => ({ ask: mocks.ask }));
vi.mock("@/workbench/projectWindow", () => ({ openRemoteProject: mocks.open }));
vi.mock("@/workbench/contributions", () => ({ notifications: () => ({ notify: mocks.notify }) }));

import { reopenInContainer } from "./container";

const project = (root: string) => ({ root, name: "app", trusted: true }) as never;

beforeEach(() => {
  vi.clearAllMocks();
  mocks.requirements.mockResolvedValue({ status: "ok", data: { shortfalls: [], docker: null } });
  useRemote.setState({ session: null });
  useProject.setState({ project: project("/Users/me/app") });
});

it("opens the local project's dev container", async () => {
  mocks.open.mockResolvedValue(true);
  await reopenInContainer();
  expect(mocks.open).toHaveBeenCalledWith(
    { kind: "devContainer", folder: "/Users/me/app", config: "" },
    "/Users/me/app",
  );
  expect(mocks.notify).not.toHaveBeenCalled();
});

it("does nothing in a remote window or without a project", async () => {
  useRemote.setState({
    session: { target: { kind: "ssh", config: "a" }, root: "/srv/app", host: "a", os: "linux", commands: [] },
  });
  await reopenInContainer();
  useRemote.setState({ session: null });
  useProject.setState({ project: null });
  await reopenInContainer();
  expect(mocks.open).not.toHaveBeenCalled();
});

it("reports why the container could not be opened, but not a cancel", async () => {
  mocks.open.mockRejectedValueOnce(new Error("The Dev Containers CLI is not installed."));
  await reopenInContainer();
  expect(mocks.notify).toHaveBeenCalledWith(
    expect.objectContaining({ level: "error", body: "The Dev Containers CLI is not installed." }),
  );
  mocks.notify.mockClear();
  mocks.open.mockRejectedValueOnce(new IpcError({ kind: "cancelled", message: "Project opening cancelled" }));
  await reopenInContainer();
  expect(mocks.notify).not.toHaveBeenCalled();
});

const GB = 1024 ** 3;
const short = {
  status: "ok",
  data: {
    docker: { cpus: 4, memory: 8 * GB },
    shortfalls: [
      { resource: "cpus", required: 8, available: 4 },
      { resource: "memory", required: 16 * GB, available: 7.7 * GB },
    ],
  },
};

it("asks before building when Docker is smaller than the project asks for", async () => {
  mocks.open.mockResolvedValue(true);
  mocks.requirements.mockResolvedValue(short);
  mocks.ask.mockResolvedValue({ button: "reopen", checked: false });
  await reopenInContainer();
  expect(mocks.requirements).toHaveBeenCalledWith("/Users/me/app", "");
  expect(mocks.ask).toHaveBeenCalledWith(
    expect.objectContaining({
      title: "This machine may be too small for the dev container",
      body: "The project asks for at least 8 CPUs; Docker has 4. The project asks for at least 16 GB of memory; Docker has 7.7 GB.",
      buttons: [{ id: "reopen", label: "Reopen Anyway", primary: true }],
    }),
  );
  expect(mocks.open).toHaveBeenCalledOnce();
});

it("does not build when the warning is cancelled", async () => {
  mocks.requirements.mockResolvedValue(short);
  mocks.ask.mockResolvedValue({ button: "cancel", checked: false });
  await reopenInContainer();
  expect(mocks.open).not.toHaveBeenCalled();
  expect(mocks.notify).not.toHaveBeenCalled();
});

it("goes on when the check fails and shows no dialog when nothing is short", async () => {
  mocks.open.mockResolvedValue(true);
  mocks.requirements.mockResolvedValueOnce({ status: "error", error: { kind: "internal", message: "no docker" } });
  await reopenInContainer();
  await reopenInContainer();
  expect(mocks.ask).not.toHaveBeenCalled();
  expect(mocks.open).toHaveBeenCalledTimes(2);
});
