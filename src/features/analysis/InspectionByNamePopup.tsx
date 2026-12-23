/** The inspection list of Run Inspection by Name. */
import { useMemo } from "react";
import { tx } from "@/platform/i18n";
import { Popup, SelectListbox } from "@/ui";
import type { InspectionChoice } from "./inspectionByName";
import styles from "./InspectionByNamePopup.module.css";

export function InspectionByNamePopup({
  choices,
  onChoose,
  onClose,
}: {
  choices: readonly InspectionChoice[];
  onChoose: (inspection: InspectionChoice) => void;
  onClose: () => void;
}) {
  const options = useMemo(
    () =>
      choices.map((c) => ({
        value: c.id,
        label: c.name,
        detail: c.detail,
        keywords: c.source,
        verbatim: true,
        verbatimDetail: true,
      })),
    [choices],
  );
  return (
    <Popup
      open
      onClose={onClose}
      anchor="center"
      aria-label={tx("Run Inspection by Name")}
      className={styles.popup}
      trapFocus
    >
      <div className={styles.heading}>{tx("Run Inspection by Name")}</div>
      <SelectListbox
        searchable
        alignDetails
        value={null}
        options={options}
        listClassName={styles.list}
        searchLabel="Filter inspections"
        empty={<div className={styles.empty}>{tx("No inspections match.")}</div>}
        onChoose={(id) => onChoose(choices.find((c) => c.id === id)!)}
        aria-label="Inspections"
      />
    </Popup>
  );
}
