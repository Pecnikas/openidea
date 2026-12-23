/** Check RegExp: the expression of a literal and a sample text it is tried on while typing. */
import { useEffect, useId, useState } from "react";
import { Icon, Input, Popup, T, type IconName } from "@/ui";
import { tx, useTx } from "@/platform/i18n";
import { closePopup, type LspPopup } from "./popupStore";
import { checkRegExp, regexpError, type RegExpResult } from "./regexpCheck";
import styles from "./CheckRegExpPopup.module.css";

/** Typing pauses this long before a check starts, so a slow expression isn't started on every key. */
const CHECK_DELAY_MS = 100;
/** The previous result stays up this long before "Checking…" replaces it (no flicker on ordinary checks). */
const CHECKING_DELAY_MS = 300;

type Status = RegExpResult | "idle" | "checking";

function describe(status: Status): { text: string; icon?: IconName; className?: string } {
  switch (status) {
    case "idle":
      return { text: tx("Type a sample to check") };
    case "checking":
      return { text: tx("Checking…") };
    case "whole":
      return { text: tx("Matches the whole sample"), icon: "success", className: styles.match };
    case "part":
      return { text: tx("Matches only part of the sample"), icon: "warning" };
    case "none":
      return { text: tx("Does not match the sample"), icon: "error", className: styles.error };
    case "timeout":
      return { text: tx("Timed out: the expression is too slow on this sample"), icon: "warning" };
    case "failed":
      return { text: tx("The expression could not be checked"), icon: "warning" };
  }
}

function useCheck(source: string, flags: string, sample: string | null, valid: boolean): Status {
  const [status, setStatus] = useState<Status>("idle");
  const active = valid && sample !== null;
  useEffect(() => {
    if (!active) return;
    let abandon: (() => void) | undefined;
    const checking = setTimeout(() => setStatus("checking"), CHECKING_DELAY_MS);
    const start = setTimeout(() => {
      abandon = checkRegExp({ source, flags, sample }, (result) => {
        clearTimeout(checking);
        setStatus(result);
      });
    }, CHECK_DELAY_MS);
    return () => {
      clearTimeout(checking);
      clearTimeout(start);
      abandon?.();
    };
  }, [active, source, flags, sample]);
  return active ? status : "idle";
}

export function CheckRegExpPopup({ popup }: { popup: Extract<LspPopup, { kind: "checkRegExp" }> }) {
  const t = useTx();
  const id = useId();
  const [source, setSource] = useState(popup.source);
  // Null until the field is edited: an empty sample is one worth checking only when the user made it empty.
  const [sample, setSample] = useState<string | null>(null);
  const error = regexpError(source, popup.flags);
  const status = useCheck(source, popup.flags, sample, error === null);
  const result = describe(status);
  return (
    <Popup
      open
      anchor={popup.anchor}
      placement="bottom-start"
      onClose={(reason) => {
        closePopup();
        // The ⌥↵ list this popup was opened from is gone: there is no focus for the popup to restore.
        if (reason === "escape") popup.onEscape();
      }}
      // The sample is often copied from another window.
      closeOnDeactivate={false}
      trapFocus
      aria-label={t("Check RegExp")}
      className={styles.popup}
    >
      <div className={styles.labels}>
        <label htmlFor={`${id}-source`}>
          <T>Regular expression</T>
        </label>
        {popup.flags && <span>{tx`Flags: ${popup.flags}`}</span>}
      </div>
      <Input
        id={`${id}-source`}
        mono
        value={source}
        readOnly={popup.readOnly}
        invalid={error !== null}
        aria-describedby={`${id}-status`}
        onChange={(e) => {
          setSource(e.target.value);
          popup.onChange(e.target.value);
        }}
      />
      <label className={styles.labels} htmlFor={`${id}-sample`}>
        <T>Sample text</T>
      </label>
      <textarea
        id={`${id}-sample`}
        data-autofocus
        className={styles.sample}
        rows={3}
        spellCheck={false}
        autoComplete="off"
        autoCorrect="off"
        autoCapitalize="off"
        aria-describedby={`${id}-status`}
        value={sample ?? ""}
        onChange={(e) => setSample(e.target.value)}
      />
      <div id={`${id}-status`} role="status" className={styles.status}>
        {error !== null ? (
          <>
            <Icon name="error" />
            <span className={styles.error}>{error}</span>
          </>
        ) : (
          <>
            {result.icon && <Icon name={result.icon} />}
            <span className={result.className}>{result.text}</span>
          </>
        )}
      </div>
    </Popup>
  );
}
