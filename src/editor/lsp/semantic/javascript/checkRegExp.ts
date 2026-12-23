/** Check RegExp: tries the regular expression literal at the caret against a sample and edits it from the popup. */
import { isolateHistory } from "@codemirror/commands";
import { syntaxTree } from "@codemirror/language";
import { Transaction, type EditorState } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import type { SyntaxNode } from "@lezer/common";
import type { ContributedIntention } from "@/editor/api";
import { tx } from "@/platform/i18n";
import { docOf } from "../../lsp";
import { caretAnchor, closePopup, openPopup } from "../../popupStore";
import { regexpError } from "../../regexpCheck";

const LANGUAGES = new Set(["javascript", "javascriptreact", "typescript", "typescriptreact"]);

interface RegExpLiteral {
  from: number;
  /** The text between the slashes, as written. */
  source: string;
  flags: string;
}

/** Walks `text` as the language reads a literal's body: `\` escapes one character, and `/` in `[…]` is literal. */
function* bodyChars(text: string): Generator<{ at: number; char: string; escaped: boolean; inClass: boolean }> {
  let inClass = false;
  for (let at = 0; at < text.length; at++) {
    const escaped = text[at] === "\\" && at + 1 < text.length;
    if (escaped) at++;
    const char = text[at]!;
    if (!escaped && char === "[") inClass = true;
    else if (!escaped && char === "]") inClass = false;
    yield { at, char, escaped, inClass };
  }
}

/** The JavaScript or TypeScript regular expression literal around the selection. */
export function regexpLiteralAt(state: EditorState): RegExpLiteral | null {
  const { from, to } = state.selection.main;
  for (const side of [1, -1] as const) {
    let node: SyntaxNode | null = syntaxTree(state).resolveInner(from, side);
    while (node && node.name !== "RegExp") node = node.parent;
    if (!node || to > node.to) continue;
    const body = state.sliceDoc(node.from + 1, node.to);
    // The parser also accepts a literal the line's end cuts off.
    for (const { at, char, escaped, inClass } of bodyChars(body))
      if (char === "/" && !escaped && !inClass)
        return { from: node.from, source: body.slice(0, at), flags: body.slice(at + 1) };
  }
  return null;
}

const LINE_BREAKS: Record<string, string> = { "\n": "\\n", "\r": "\\r", "\u2028": "\\u2028", "\u2029": "\\u2029" };

/** `source` as the body of a literal: an unescaped `/` or a line break would end it, and `//` is a comment. */
export function literalBody(source: string): string {
  if (!source) return "(?:)";
  let out = "";
  for (const { char, escaped, inClass } of bodyChars(source)) {
    if (LINE_BREAKS[char]) out += LINE_BREAKS[char];
    else if (escaped) out += `\\${char}`;
    else out += char === "/" && !inClass ? "\\/" : char;
  }
  return out;
}

/** The smallest replacement turning `a` (at `from`) into `b`, so the caret stays where it was. */
function replacement(from: number, a: string, b: string) {
  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start++;
  let end = 0;
  while (end < Math.min(a.length, b.length) - start && a[a.length - 1 - end] === b[b.length - 1 - end]) end++;
  return { from: from + start, to: from + a.length - end, insert: b.slice(start, b.length - end) };
}

/**
 * Writes the popup's expression to its literal. While the popup is open its edits stay out of the undo
 * history; `finish` records what they come to as one step.
 */
export function regexpLiteralEditor(view: EditorView, { from, source, flags }: RegExpLiteral) {
  const original = `/${source}/${flags}`;
  let start = from;
  let current = original;
  let length = view.state.doc.length;

  /** Finds the literal again after a change from elsewhere (an agent, another window) before or after it. */
  const locate = () => {
    const { doc } = view.state;
    for (const at of [start, start + doc.length - length])
      if (at >= 0 && doc.sliceString(at, at + current.length) === current) {
        start = at;
        length = doc.length;
        return true;
      }
    return false;
  };

  return {
    /** Writes a valid expression; an invalid one leaves the literal as it is. False when the literal is gone. */
    write(next: string): boolean {
      if (!locate()) return false;
      if (regexpError(next, flags) !== null) return true;
      const text = next === source ? original : `/${literalBody(next)}/${flags}`;
      if (text === current) return true;
      view.dispatch({
        changes: replacement(start, current, text),
        annotations: Transaction.addToHistory.of(false),
        userEvent: "input",
      });
      // A document that turned read-only drops the change.
      if (view.state.sliceDoc(start, start + text.length) !== text) return false;
      current = text;
      length = view.state.doc.length;
      return true;
    },
    finish() {
      if (current === original || !locate()) return;
      const { selection } = view.state;
      view.dispatch({
        changes: replacement(start, current, original),
        annotations: Transaction.addToHistory.of(false),
      });
      view.dispatch({
        changes: replacement(start, original, current),
        selection,
        annotations: isolateHistory.of("full"),
        userEvent: "input",
      });
    },
  };
}

function openCheckRegExp(view: EditorView) {
  const literal = regexpLiteralAt(view.state);
  if (!literal) return;
  const editor = regexpLiteralEditor(view, literal);
  openPopup({
    kind: "checkRegExp",
    anchor: caretAnchor(view, view.state.selection.main.head),
    source: literal.source,
    flags: literal.flags,
    readOnly: view.state.readOnly,
    onChange: (source) => {
      if (!editor.write(source)) closePopup();
    },
    onEscape: () => view.focus(),
    onClose: editor.finish,
  });
}

export function checkRegExpIntentions(view: EditorView): ContributedIntention[] {
  if (!LANGUAGES.has(docOf(view)?.language ?? "") || !regexpLiteralAt(view.state)) return [];
  return [
    {
      id: "javascript.checkRegExp",
      label: tx("Check RegExp"),
      icon: "bulb",
      run: () => openCheckRegExp(view),
    },
  ];
}
