import { expect, it, vi } from "vitest";
import { showToolWindow } from "@/workbench/toolwindows/store";
import { appActions } from "../appActions";

vi.mock("@/workbench/toolwindows/store", () => ({ showToolWindow: vi.fn() }));

it("opens the Remote Activity tool window from Help", async () => {
  const action = appActions().find((a) => a.id === "remote.showActivityLog");
  expect(action).toMatchObject({ title: "Show Remote Activity Log", when: "projectOpen" });
  await action!.run({} as never);
  expect(showToolWindow).toHaveBeenCalledWith("remoteActivity", true);
});
