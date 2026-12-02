/** Reopen in Container: the local project's dev container, opened as a remote project. */
import { tx } from "@/platform/i18n";
import { call, commands, isCancelled, type Shortfall } from "@/platform/ipc";
import { useProject } from "@/platform/project";
import { isRemoteWindow } from "@/platform/remote";
import { formatSize } from "@/features/perf/format";
import { notifications } from "@/workbench/contributions";
import { ask } from "@/workbench/messages";
import { openRemoteProject } from "@/workbench/projectWindow";

function shortfallText({ resource, required, available }: Shortfall): string {
  if (resource === "cpus") return tx`The project asks for at least ${required} CPUs; Docker has ${available}.`;
  const memNeeded = formatSize(required);
  const memHave = formatSize(available);
  return tx`The project asks for at least ${memNeeded} of memory; Docker has ${memHave}.`;
}

/** Whether to go on: false when Docker is smaller than `hostRequirements` and the user cancels. A failed check never blocks. */
async function acceptRequirements(root: string): Promise<boolean> {
  const check = await call(commands.devcontainerRequirements(root, "")).catch(() => null);
  if (!check?.shortfalls.length) return true;
  const r = await ask({
    title: tx("This machine may be too small for the dev container"),
    body: check.shortfalls.map(shortfallText).join(" "),
    buttons: [{ id: "reopen", label: tx("Reopen Anyway"), primary: true }],
    icon: "warning",
  });
  return r.button === "reopen";
}

/**
 * Builds or starts the dev container of this window's local project (its `devcontainer.json`)
 * and opens the project there. The folder must be trusted: building it runs the project's commands.
 */
export async function reopenInContainer(): Promise<void> {
  const project = useProject.getState().project;
  if (!project || isRemoteWindow()) return;
  try {
    if (!(await acceptRequirements(project.root))) return;
    await openRemoteProject({ kind: "devContainer", folder: project.root, config: "" }, project.root);
  } catch (e) {
    if (isCancelled(e)) return;
    notifications().notify({
      group: "remote",
      level: "error",
      title: tx("Could not reopen the project in a container"),
      body: e instanceof Error ? e.message : String(e),
    });
  }
}
