import { create } from "zustand";
import { useProject } from "@/platform/project";
import { showToolWindow } from "@/workbench/toolwindows/store";
import { lazyWhen } from "@/ui";

export const useRemoteActivityDialog = create<{ open: boolean }>(() => ({ open: false }));

/** The tool window with a project; a dialog on Welcome and in LightEdit, which have no tool windows. */
export function showRemoteActivityLog() {
  if (useProject.getState().project) showToolWindow("remoteActivity", true);
  else useRemoteActivityDialog.setState({ open: true });
}

export const RemoteActivityOverlay = lazyWhen(
  () => useRemoteActivityDialog((s) => s.open),
  () => import("./RemoteActivityDialogContent").then((m) => m.RemoteActivityDialogContent),
);
