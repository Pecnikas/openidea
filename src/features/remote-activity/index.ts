/** Remote Activity tool window: the audit log of remote sessions, read only. */
import { registerActions } from "@/platform/actions";
import { registerToolWindow } from "@/workbench/contributions";
import { lazyComponent } from "@/ui";
import { view } from "./bridge";

export function activate(): () => void {
  const disposers = [
    registerToolWindow({
      id: "remoteActivity",
      title: "Remote Activity",
      icon: "toolwindow-remote-activity",
      anchor: "bottom",
      // Listed under the stripe's "…" until first opened: most users never record remote sessions.
      stripe: "onUse",
      order: 27,
      component: lazyComponent(() => import("./RemoteActivityView").then((m) => m.RemoteActivityView)),
      requiresProject: false,
    }),
    registerActions([
      {
        id: "remoteActivity.verify",
        title: "Verify Remote Activity Log",
        category: "Tools",
        icon: "check",
        enabled: () => !!view.verify,
        run: () => view.verify?.(),
      },
      {
        id: "remoteActivity.refresh",
        title: "Refresh Remote Activity",
        category: "Tools",
        icon: "refresh",
        enabled: () => !!view.refresh,
        run: () => view.refresh?.(),
      },
    ]),
  ];
  return () => disposers.reverse().forEach((d) => d());
}
