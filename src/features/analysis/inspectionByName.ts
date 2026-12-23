/**
 * Run Inspection by Name: the inspections Inspect Code can run on their own. Language servers and
 * the codes they have reported, as in Settings › Inspections; the checks the IDE does itself aren't
 * part of Inspect Code.
 */
import type { Diagnostic } from "@/platform/ipc";
import {
  codeInspectionId,
  diagnosticInspection,
  producerInspectionId,
  producerOf,
  type InspectionRef,
  type ProfileOverrides,
  type SeenCode,
} from "@/platform/inspections";

export interface NamedInspection extends InspectionRef {
  /** The language server that reports it. */
  producer: string;
}

export interface InspectionChoice extends NamedInspection {
  /** A server's languages, or a message seen with the code. */
  detail: string;
  /** What the code's problems are shown under when it isn't the server (`clippy` of rust-analyzer). */
  source: string;
}

/** The servers of `languages` by name, each followed by the codes it has reported. */
export function inspectionChoices(
  languages: readonly { name: string; servers: readonly string[] }[],
  seen: readonly SeenCode[],
): InspectionChoice[] {
  const servedBy = new Map<string, string[]>();
  for (const l of languages) for (const s of l.servers) servedBy.set(s, [...(servedBy.get(s) ?? []), l.name]);
  return [...servedBy]
    .sort(([a], [b]) => a.localeCompare(b))
    .flatMap(([producer, names]) => {
      const id = producerInspectionId(producer);
      const codes = seen
        .filter((c) => c.producer === producer)
        .sort((a, b) => a.code.localeCompare(b.code, undefined, { numeric: true }));
      return [
        { id, producer, name: producer, detail: names.join(", "), source: "" },
        ...codes.map((c) => ({
          id: codeInspectionId(id, c.code),
          producer,
          name: `${producer} ${c.code}`,
          detail: c.sample,
          source: c.source,
        })),
      ];
    });
}

/** Whether `d` is one of the inspection's problems: of its code, or any of its server. */
export function reportedBy(inspection: InspectionRef, d: Diagnostic): boolean {
  const producer = producerOf(d);
  return producerInspectionId(producer) === inspection.id || diagnosticInspection(producer, d)?.id === inspection.id;
}

/** `profile` with the inspection on: chosen by name it runs even when the profile has it off. */
export function withInspectionOn(profile: ProfileOverrides, { id, producer }: NamedInspection): ProfileOverrides {
  const server = producerInspectionId(producer);
  return {
    ...profile,
    [server]: { ...profile[server], enabled: true },
    [id]: { ...profile[id], enabled: true },
  };
}
