/** Languages with their language servers, for the lists of inspections. */
import { commands, isTauri } from "./ipc";
import { onLanguageListChanged } from "./languageList";

export interface LanguageServers {
  name: string;
  servers: readonly string[];
}

let languagesCache: LanguageServers[] | null = null;
onLanguageListChanged(() => (languagesCache = null));

export function cachedInspectionLanguages(): LanguageServers[] {
  return languagesCache ?? [];
}

export async function loadInspectionLanguages(): Promise<LanguageServers[]> {
  if (languagesCache) return languagesCache;
  if (!isTauri()) return [];
  const list = await commands.languages();
  languagesCache = list.map((l) => ({ name: l.name, servers: l.languageServers ?? [] }));
  return languagesCache;
}
