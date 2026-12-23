import { afterEach, describe, expect, it } from "vitest";
import { history, redo, undo, undoDepth } from "@codemirror/commands";
import { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { remoteChange } from "@/editor/api";
import { completedSyntaxTree } from "@/test/syntax";
import { findLanguageDescription, loadSupport } from "../../../core/cm/languages";
import { literalBody, regexpLiteralAt, regexpLiteralEditor } from "./checkRegExp";

const supports = {
  ts: await loadSupport(findLanguageDescription("TypeScript", "demo.ts")!),
  tsx: await loadSupport(findLanguageDescription("TSX", "demo.tsx")!),
  js: await loadSupport(findLanguageDescription("JavaScript", "demo.js")!),
};

/** The state of `text`, whose caret (or selection ends) is marked with `¦`. */
function stateOf(text: string, kind: keyof typeof supports = "ts") {
  const [before, middle, after] = text.split("¦");
  const doc = [before, middle, after].join("");
  const anchor = before!.length;
  const head = after === undefined ? anchor : anchor + middle!.length;
  const state = EditorState.create({
    doc,
    selection: { anchor, head },
    extensions: [supports[kind]!, history()],
  });
  completedSyntaxTree(state);
  return state;
}
const at = (text: string, kind?: keyof typeof supports) => {
  const literal = regexpLiteralAt(stateOf(text, kind));
  return literal && [literal.source, literal.flags];
};

describe("regexpLiteralAt", () => {
  it("finds the literal at the caret, its edges and its flags included", () => {
    expect(at("const a = ¦/b+/gi;")).toEqual(["b+", "gi"]);
    expect(at("const a = /b¦+/gi;")).toEqual(["b+", "gi"]);
    expect(at("const a = /b+/gi¦;")).toEqual(["b+", "gi"]);
    expect(at("const a = ¦/b+/gi¦;")).toEqual(["b+", "gi"]);
    expect(at("a.replace(/[/\\]]\\/¦x/, '')", "js")).toEqual(["[/\\]]\\/x", ""]);
    expect(at("const a = <b c={/d¦/u}>/no/</b>;", "tsx")).toEqual(["d", "u"]);
  });

  it("is not offered outside a literal", () => {
    expect(at("const a = b /¦ c / d;")).toBeNull();
    expect(at("const a = '/b¦/g';")).toBeNull();
    expect(at("const a = `/b¦/g`;")).toBeNull();
    expect(at("// see /b¦/g")).toBeNull();
    expect(at("/* /b¦/g */")).toBeNull();
    expect(at("const a = <b>/n¦o/</b>;", "tsx")).toBeNull();
    expect(at("cons¦t a = /b/;")).toBeNull();
    expect(at("const a = /b¦/ + c¦;")).toBeNull();
    // Not closed on its line.
    expect(at("const a = /b¦\nc")).toBeNull();
  });
});

describe("literalBody", () => {
  it("escapes what would end the literal", () => {
    expect(literalBody("https?://a/b")).toBe("https?:\\/\\/a\\/b");
    expect(literalBody("a\nb\u2028\\\n")).toBe("a\\nb\\u2028\\n");
  });

  it("keeps what is already escaped or needs no escape", () => {
    expect(literalBody("a\\/b[/\\]/]\\\\")).toBe("a\\/b[/\\]/]\\\\");
    expect(literalBody("\\\\/")).toBe("\\\\\\/");
  });

  it("never writes a comment for an empty expression", () => {
    expect(literalBody("")).toBe("(?:)");
  });
});

describe("regexpLiteralEditor", () => {
  const views: EditorView[] = [];
  afterEach(() => views.splice(0).forEach((v) => v.destroy()));
  const open = (text: string) => {
    const view = new EditorView({ state: stateOf(text) });
    views.push(view);
    return { view, editor: regexpLiteralEditor(view, regexpLiteralAt(view.state)!) };
  };
  const text = (view: EditorView) => view.state.doc.toString();

  it("updates the literal while typing, as one undo step", () => {
    const { view } = open("x = /a¦/g;");
    view.dispatch({ changes: { from: 0, insert: "y = " }, userEvent: "input.type" });
    const session = regexpLiteralEditor(view, regexpLiteralAt(view.state)!);
    const depth = undoDepth(view.state);
    for (const source of ["ab", "ab/", "ab/c"]) expect(session.write(source)).toBe(true);
    expect(text(view)).toBe("y = x = /ab\\/c/g;");
    session.finish();
    expect(text(view)).toBe("y = x = /ab\\/c/g;");
    expect(undoDepth(view.state)).toBe(depth + 1);
    view.dispatch({ changes: { from: 0, insert: "z" }, userEvent: "input.type" });
    undo(view);
    expect(text(view)).toBe("y = x = /ab\\/c/g;");
    undo(view);
    expect(text(view)).toBe("y = x = /a/g;");
    redo(view);
    expect(text(view)).toBe("y = x = /ab\\/c/g;");
  });

  it("never writes an invalid expression, and restores the original text as it was", () => {
    const { view, editor } = open("x = /[/]\\/¦a/;");
    editor.write("(");
    expect(text(view)).toBe("x = /[/]\\/a/;");
    editor.write("");
    expect(text(view)).toBe("x = /(?:)/;");
    editor.write("[/]\\/a");
    expect(text(view)).toBe("x = /[/]\\/a/;");
    const depth = undoDepth(view.state);
    editor.finish();
    expect(undoDepth(view.state)).toBe(depth);
  });

  it("follows the literal when the file changes around it, and stops when it is gone", () => {
    const { view, editor } = open("x = /a¦/;");
    editor.write("ab");
    view.dispatch({ changes: { from: 0, insert: "// note\n" }, annotations: remoteChange.of(true) });
    expect(editor.write("abc")).toBe(true);
    expect(text(view)).toBe("// note\nx = /abc/;");
    editor.finish();
    undo(view);
    expect(text(view)).toBe("// note\nx = /a/;");
    view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: "" } });
    expect(editor.write("d")).toBe(false);
    expect(text(view)).toBe("");
  });
});
