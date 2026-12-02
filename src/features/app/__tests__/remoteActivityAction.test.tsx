import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { useProject } from "@/platform/project";
import { showToolWindow } from "@/workbench/toolwindows/store";
import { appActions } from "../appActions";
import { RemoteActivityOverlay } from "../RemoteActivityDialog";

vi.mock("@/workbench/toolwindows/store", () => ({ showToolWindow: vi.fn() }));
vi.mock("@/features/remote-activity/RemoteActivityView", () => ({
  RemoteActivityView: () => <button type="button">First control</button>,
}));

const action = () => appActions().find((a) => a.id === "remote.showActivityLog")!;

afterEach(() => {
  useProject.setState({ project: null });
  vi.clearAllMocks();
});

it("is available without a project", () => {
  expect(action()).toMatchObject({ title: "Show Remote Activity Log" });
  expect(action().when).toBeUndefined();
});

it("opens the tool window when a project is open", async () => {
  useProject.setState({ project: { root: "/p" } as never });
  await action().run({} as never);
  expect(showToolWindow).toHaveBeenCalledWith("remoteActivity", true);
});

it("opens a dialog on Welcome, focuses its first control and closes on Escape", async () => {
  render(<RemoteActivityOverlay />);
  await act(async () => {
    await action().run({} as never);
  });
  expect(showToolWindow).not.toHaveBeenCalled();
  const dialog = await screen.findByRole("dialog", { name: "Remote Activity" });
  expect(await screen.findByRole("button", { name: "First control" })).toHaveFocus();
  await userEvent.keyboard("{Escape}");
  expect(dialog).not.toBeInTheDocument();
});
