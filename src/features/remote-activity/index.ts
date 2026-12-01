/** Remote Activity tool window: the audit log of remote sessions, read only. */
import { registerToolWindow } from "@/workbench/contributions";
import { lazyComponent } from "@/ui";

export function activate(): () => void {
  return registerToolWindow({
    id: "remoteActivity",
    title: "Remote Activity",
    icon: "toolwindow-remote-activity",
    anchor: "bottom",
    // Listed under the stripe's "…" until first opened: most users never record remote sessions.
    stripe: "onUse",
    order: 27,
    component: lazyComponent(() => import("./RemoteActivityView").then((m) => m.RemoteActivityView)),
    requiresProject: false,
  });
}
