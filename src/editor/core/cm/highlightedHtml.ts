/** Highlighted text as HTML: Copy as Rich Text and Export to HTML. */
import type { Text } from "@codemirror/state";
import type { Tree } from "@lezer/common";
import { highlightTree } from "@lezer/highlight";
import { openideaHighlightStyle } from "./highlight";

export const escapeHtml = (s: string) =>
  s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

/** Passes on the text of `[from, to)` piece by piece, with the highlight classes of each token (`null`: plain text). */
export function eachHighlightedToken(
  doc: Text,
  tree: Tree,
  from: number,
  to: number,
  emit: (text: string, cls: string | null) => void,
) {
  let pos = from;
  highlightTree(
    tree,
    openideaHighlightStyle,
    (a, b, cls) => {
      const s = Math.max(a, from);
      const e = Math.min(b, to);
      if (e <= s) return;
      if (s > pos) emit(doc.sliceString(pos, s), null);
      emit(doc.sliceString(s, e), cls);
      pos = e;
    },
    from,
    to,
  );
  if (pos < to) emit(doc.sliceString(pos, to), null);
}

/**
 * Resolves highlight classes to the CSS declarations they compute to inside an editor's `content`.
 * `effects`: also the token's background and underline, wavy line…
 */
export function highlightClassStyles(content: HTMLElement, effects = false): (cls: string) => string {
  const styles = new Map<string, string>();
  const probe = document.createElement("span");
  // Bold = heavier than the editor's main weight (Typography Settings).
  const regular = Number(getComputedStyle(content).fontWeight) || 400;
  return (cls) => {
    let s = styles.get(cls);
    if (s === undefined) {
      probe.className = cls;
      // Only while it is read: CodeMirror removes elements it doesn't know from its content.
      content.appendChild(probe);
      const cs = getComputedStyle(probe);
      s = `color:${cs.color};${cs.fontStyle !== "normal" ? `font-style:${cs.fontStyle};` : ""}${Number(cs.fontWeight) > regular ? "font-weight:bold;" : ""}`;
      if (effects) {
        const line = cs.textDecorationLine;
        if (line && line !== "none")
          s += `text-decoration:${line} ${cs.textDecorationStyle} ${cs.textDecorationColor};`;
        // The scheme's token background, painted as a gradient in the editor.
        if (cs.backgroundImage?.startsWith("linear-gradient(")) s += `background:${cs.backgroundImage};`;
      }
      probe.remove();
      styles.set(cls, s);
    }
    return s;
  };
}
