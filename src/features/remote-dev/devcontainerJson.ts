import { tx } from "@/platform/i18n";
import { call, commands, type RemoteSession } from "@/platform/ipc";
import { editorService } from "@/workbench/contributions";

/** The project folder is bind-mounted, so the local `devcontainer.json` is also at `session.root` + its path in the folder. */
async function devcontainerJsonPath(session: RemoteSession): Promise<string | null> {
  if (session.target.kind !== "devContainer") return null;
  const root = session.root.replace(/\/+$/, "");
  const config = session.target.config.replaceAll("\\", "/");
  if (config) return `${root}/${config}`;
  const first = `${root}/.devcontainer/devcontainer.json`;
  return (await call(commands.fsEntryKind(first)).catch(() => null)) ? first : `${root}/.devcontainer.json`;
}

/** Notification actions: Open devcontainer.json, where `runArgs` sets the memory limit. */
export function openDevcontainerJsonActions(session: RemoteSession | null): Array<{ label: string; run: () => void }> {
  if (session?.target.kind !== "devContainer") return [];
  const run = async () => {
    const path = await devcontainerJsonPath(session);
    if (path) await editorService().openFile(path);
  };
  return [{ label: tx("Open devcontainer.json"), run: () => void run() }];
}
