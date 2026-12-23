/** Run Inspection by Name…: one language server, or one of the diagnostic codes it reports. */
import { tx } from "@/platform/i18n";
import {
  cachedInspectionLanguages,
  loadInspectionLanguages,
  type LanguageServers,
} from "@/platform/inspectionLanguages";
import {
  codeInspectionId,
  inspectionProfile,
  inspectionSettings,
  knownDiagnosticCodes,
  producerInspectionId,
  seenDiagnosticCodes,
  type ProfileOverrides,
  type SeenCode,
} from "@/platform/inspections";
import { pickItems } from "@/workbench/inputDialogs";
import { showInspectCodeDialog } from "./AnalysisDialogs";
import type { NamedInspection } from "./inspect";

export interface InspectionChoice {
  inspection: NamedInspection;
  description: string;
  /** Lower-case text the query is looked up in. */
  search: string;
}

/**
 * The servers of `languages`, each followed by its known codes. Inspect Code runs
 * these only, so plugins, the IDE's own checks and unknown producers are left out.
 */
export function inspectionChoices(
  languages: readonly LanguageServers[],
  seen: readonly SeenCode[],
  overrides: readonly ProfileOverrides[] = [],
): InspectionChoice[] {
  const known = knownDiagnosticCodes(seen, overrides);
  const servedBy = new Map<string, string[]>();
  for (const l of languages) for (const s of l.servers) servedBy.set(s, [...(servedBy.get(s) ?? []), l.name]);
  return [...servedBy]
    .sort(([a], [b]) => a.localeCompare(b))
    .flatMap(([server, names]) => {
      const id = producerInspectionId(server);
      const served = names.join(", ");
      const choice = (inspection: NamedInspection, description: string, extra = ""): InspectionChoice => ({
        inspection,
        description,
        search: `${inspection.label} ${description} ${served} ${extra}`.toLowerCase(),
      });
      const codes = [...(known.get(server)?.values() ?? [])].sort((a, b) =>
        a.code.localeCompare(b.code, undefined, { numeric: true }),
      );
      return [
        choice({ id, server, label: server }, tx`All problems in ${served} files`),
        ...codes.map((c) =>
          choice(
            { id: codeInspectionId(id, c.code), server, code: c.code, label: `${server} ${c.code}` },
            c.sample,
            c.source,
          ),
        ),
      ];
    });
}

/** Whether `choice` contains every word of `query`, as the search in Settings › Editor › Inspections. */
export function matchesInspection(choice: InspectionChoice, query: string): boolean {
  return query
    .toLowerCase()
    .split(/\s+/)
    .every((word) => choice.search.includes(word));
}

/** Asks for an inspection, then for the scope to run it on. */
export async function runInspectionByName(): Promise<void> {
  const languages = await loadInspectionLanguages().catch(cachedInspectionLanguages);
  const settings = inspectionSettings();
  const choices = new Map(
    inspectionChoices(languages, seenDiagnosticCodes(), [settings.default, settings.project, inspectionProfile()]).map(
      (c) => [c.inspection.id, c],
    ),
  );
  const picked = await pickItems({
    title: "Run Inspection by Name",
    items: [...choices].map(([key, c]) => ({ key, label: c.inspection.label, description: c.description })),
    multiple: false,
    filter: true,
    filterPlaceholder: tx("Search inspections"),
    matches: (key, query) => matchesInspection(choices.get(key)!, query),
  });
  const choice = picked?.[0] !== undefined ? choices.get(picked[0]) : undefined;
  if (choice) showInspectCodeDialog(choice.inspection);
}
