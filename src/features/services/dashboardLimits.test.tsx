import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ContainerResources, DockerContainer, DockerContainerStats, DockerSnapshot } from "@/platform/ipc";
import { ToolWindowShownProvider } from "@/workbench/contributions";

const backend = vi.hoisted(() => ({ stats: vi.fn(), resources: vi.fn(), volumeSizes: vi.fn() }));

vi.mock("@/platform/ipc", async (original) => {
  const actual = await original<typeof import("@/platform/ipc")>();
  return {
    ...actual,
    isTauri: () => true,
    commands: {
      ...actual.commands,
      dockerContainerStats: backend.stats,
      dockerContainerResources: backend.resources,
      dockerVolumeSizes: backend.volumeSizes,
    },
  };
});

import { ContainerDashboard } from "./dashboard";

const ok = <T,>(data: T) => ({ status: "ok" as const, data });
const GB = 1024 ** 3;

const stats = (cpuPerc: string, memUsage: string): DockerContainerStats => ({
  cpuPerc,
  memUsage,
  memPerc: "6.25%",
  netIo: "",
  blockIo: "",
  pids: "17",
});

const limits = (over: Partial<ContainerResources>): ContainerResources => ({
  cpus: null,
  memory: null,
  oomKilled: false,
  exitCode: 0,
  running: true,
  ...over,
});

const container: DockerContainer = {
  id: "dc-1",
  name: "app-dev",
  image: "node:22",
  command: "sleep infinity",
  state: "running",
  status: "Up 1 minute",
  ports: "",
  createdAt: "2026-04-20T05:00:00Z",
  composeProject: "",
  composeService: "",
  composeWorkingDir: "",
  composeFiles: [],
  mounts: [],
  networks: [],
};

const snapshot: DockerSnapshot = {
  availability: { kind: "ready", clientVersion: "28.0.1", serverVersion: "28.0.1", context: null },
  executable: "/usr/bin/docker",
  containers: [container],
  images: [],
  volumes: [],
  networks: [],
  errors: [],
};

const widths = () => [...document.querySelectorAll<HTMLElement>('[style*="width"]')].map((e) => e.style.width);

async function show(c: DockerContainer) {
  render(
    <ToolWindowShownProvider value={true}>
      <ContainerDashboard conn="default" container={c} snapshot={snapshot} inspectText={null} />
    </ToolWindowShownProvider>,
  );
  await act(async () => {
    await Promise.resolve();
  });
}

beforeEach(() => {
  vi.useFakeTimers();
  backend.stats.mockReset();
  backend.resources.mockReset();
  backend.volumeSizes.mockReset();
  backend.volumeSizes.mockResolvedValue(ok({}));
  vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("container limits in Resource Usage", () => {
  it("shows usage against the CPU and memory limits and reads them once", async () => {
    backend.stats.mockResolvedValue(ok(stats("150.00%", "512MiB / 7.7GiB")));
    backend.resources.mockResolvedValue(ok(limits({ cpus: 2, memory: 4 * GB })));
    await show(container);
    expect(screen.getByText("1.5 of 2 CPUs")).toBeInTheDocument();
    expect(screen.getByText("512 MB of 4 GB limit")).toBeInTheDocument();
    expect(widths()).toEqual(["75%", "12.5%"]);
    expect(backend.resources).toHaveBeenCalledTimes(1);
    expect(backend.resources).toHaveBeenCalledWith({ kind: "default" }, "dc-1");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
    });
    expect(backend.resources).toHaveBeenCalledTimes(1);
  });

  it("caps the CPU bar at the limit", async () => {
    backend.stats.mockResolvedValue(ok(stats("450.00%", "512MiB / 7.7GiB")));
    backend.resources.mockResolvedValue(ok(limits({ cpus: 2, memory: 4 * GB })));
    await show(container);
    expect(screen.getByText("4.5 of 2 CPUs")).toBeInTheDocument();
    expect(widths()[0]).toBe("100%");
  });

  it("does not present Docker's total memory as a limit", async () => {
    backend.stats.mockResolvedValue(ok(stats("12.00%", "512MiB / 7.7GiB")));
    backend.resources.mockResolvedValue(ok(limits({})));
    await show(container);
    expect(screen.getByText("0.1 CPUs (no limit)")).toBeInTheDocument();
    expect(screen.getByText("512 MB (no limit)")).toBeInTheDocument();
    expect(widths()).toHaveLength(2);
    expect(screen.queryByText(/7\.7/)).toBeNull();
  });

  it("says an exited container ran out of memory", async () => {
    backend.resources.mockResolvedValue(ok(limits({ memory: 4 * GB, oomKilled: true, exitCode: 137, running: false })));
    await show({ ...container, state: "exited", status: "Exited (137) 1 minute ago" });
    expect(screen.getByText("Ran out of its 4 GB memory limit")).toBeInTheDocument();
  });

  it("says so without a limit, and nothing when it was not killed", async () => {
    backend.resources.mockResolvedValue(ok(limits({ oomKilled: true, exitCode: 137, running: false })));
    await show({ ...container, state: "exited", status: "Exited (137) 1 minute ago" });
    expect(screen.getByText("Ran out of memory")).toBeInTheDocument();
    cleanup();
    backend.resources.mockResolvedValue(ok(limits({ exitCode: 137, running: false })));
    await show({ ...container, state: "exited", status: "Exited (137) 1 minute ago" });
    expect(screen.queryByText(/Ran out/)).toBeNull();
  });
});
