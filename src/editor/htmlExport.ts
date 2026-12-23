/** File text as a self-contained HTML page in the colours of the editor's colour scheme. */
import { EditorState, Text } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import type { Tree } from "@lezer/common";
import { codePreviewExtensions } from "@/editor/api";
import { eachHighlightedToken, escapeHtml, highlightClassStyles } from "@/editor/core/cm/highlightedHtml";
import { languageDescriptionFor, languageLoads, languagesLoadedSince, loadSupport } from "@/editor/core/cm/languages";
import { parseSliced } from "@/editor/lsp/markdown";

/** The editor's own limit for syntax highlighting: bigger documents stay plain, as in the editor. */
export const HIGHLIGHT_LIMIT = 5 * 1024 * 1024;

/** Text rendered between two yields to input. */
const SLICE_CHARS = 100_000;
/** Nested languages found by a parse may nest others (Markdown › HTML › CSS). */
const MAX_PASSES = 5;

export interface HtmlSource {
  path: string;
  title: string;
  text: string | Text;
  /** Parts of the text to export, each starting on a new line; the whole text by default. */
  ranges?: readonly { from: number; to: number }[];
  lineNumbers: boolean;
}

export interface HtmlRenderer {
  /** The page for `source`; null once `isCurrent` is false. */
  render(source: HtmlSource, isCurrent: () => boolean): Promise<string | null>;
  dispose(): void;
}

const nextTask = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

async function parse(path: string, doc: Text, isCurrent: () => boolean): Promise<Tree | null> {
  if (doc.length > HIGHLIGHT_LIMIT) return null;
  const desc = await languageDescriptionFor(path, doc.line(1).text);
  const support = desc && (await loadSupport(desc));
  if (!support) return null;
  const text = doc.toString();
  let tree: Tree | null = null;
  for (let pass = 0; pass < MAX_PASSES; pass++) {
    const mark = languageLoads();
    // oxlint-disable-next-line no-await-in-loop -- each parse finds the languages the next one needs
    tree = await parseSliced(support.language.parser, text, isCurrent);
    // oxlint-disable-next-line no-await-in-loop -- as above
    if (!tree || !(await languagesLoadedSince(mark))) break;
  }
  return tree;
}

/** Without what could end the `<style>` element. */
const cssValue = (value: string) => value.replace(/[<>{};]/g, "");

/**
 * Renders any number of files with the editor's look. The colours come from a hidden editor, so
 * they follow the colour scheme, its bold and italic, and the user's font.
 */
export async function createHtmlRenderer(): Promise<HtmlRenderer> {
  const view = new EditorView({
    state: EditorState.create({ doc: "", extensions: await codePreviewExtensions("") }),
  });
  view.dom.style.cssText = "position:fixed;top:0;left:-10000px;visibility:hidden";
  view.dom.setAttribute("aria-hidden", "true");
  view.dom.inert = true;
  document.body.appendChild(view.dom);
  const styleOf = highlightClassStyles(view.contentDOM, true);
  const content = getComputedStyle(view.contentDOM);
  const gutter = view.dom.querySelector(".cm-gutters");
  const numberColor = gutter ? getComputedStyle(gutter).color : content.color;
  const background = getComputedStyle(view.dom).backgroundColor;
  const base = [
    `:root{background:${cssValue(background)}}`,
    `body{margin:0}`,
    `pre{position:relative;margin:0;padding:8px 12px;width:max-content;font-family:${cssValue(content.fontFamily)};font-size:${cssValue(content.fontSize)};line-height:${cssValue(content.lineHeight)};color:${cssValue(content.color)}}`,
  ];

  return {
    dispose: () => view.destroy(),
    async render({ path, title, text, ranges, lineNumbers }, isCurrent) {
      const doc = typeof text === "string" ? Text.of(text.split(/\r\n?|\n/)) : text;
      const tree = await parse(path, doc, isCurrent);
      if (!isCurrent()) return null;
      const tabSize = EditorState.create({ extensions: await codePreviewExtensions(path) }).tabSize;

      const parts = ranges ?? [{ from: 0, to: doc.length }];
      const classes = new Map<string, string>();
      const classFor = (cls: string) => {
        const css = styleOf(cls);
        let name = classes.get(css);
        if (!name) classes.set(css, (name = `t${classes.size}`));
        return name;
      };
      const out: string[] = [];
      let last = 1;
      const startLine = (number: number) => {
        last = Math.max(last, number);
        // Empty: the number is generated content, which browsers neither select nor copy.
        if (lineNumbers) out.push(`<span class="n" data-n="${number}"></span>`);
      };
      for (const [i, { from, to }] of parts.entries()) {
        if (i > 0) out.push("\n");
        let number = doc.lineAt(from).number;
        startLine(number);
        const emit = (chunk: string, cls: string | null) => {
          const rows = chunk.split("\n");
          rows.forEach((row, r) => {
            if (r > 0) {
              out.push("\n");
              number++;
              // The empty last line of a text ending in a line break gets no number.
              if (number <= lastNumber) startLine(number);
            }
            if (!row) return;
            const escaped = escapeHtml(row);
            out.push(cls === null ? escaped : `<span class="${classFor(cls)}">${escaped}</span>`);
          });
        };
        const end = doc.lineAt(to);
        const lastNumber = end.from === to && to > from ? end.number - 1 : end.number;
        for (let pos = from; pos < to;) {
          // Whole lines, so that no surrogate pair or short token is cut.
          const stop = Math.min(to, doc.lineAt(Math.min(to, pos + SLICE_CHARS)).to + 1);
          if (tree) eachHighlightedToken(doc, tree, pos, stop, emit);
          else emit(doc.sliceString(pos, stop), null);
          pos = stop;
          // oxlint-disable-next-line no-await-in-loop -- yields to input between slices
          if (pos < to) await nextTask();
          if (!isCurrent()) return null;
        }
      }

      const css = [...base, `pre{tab-size:${tabSize}}`];
      if (lineNumbers) {
        const width = String(last).length;
        css.push(
          `pre{padding-left:calc(${width + 2}ch + 12px)}`,
          // Out of the flow, so that tab stops count from the start of the text.
          `.n::before{content:attr(data-n);position:absolute;left:12px;width:${width}ch;text-align:right;color:${cssValue(numberColor)};-webkit-user-select:none;user-select:none}`,
        );
      }
      for (const [declarations, name] of classes) css.push(`.${name}{${declarations.replace(/[<>{}]/g, "")}}`);
      // The line break after <pre> is dropped by the HTML parser; it keeps a leading empty line.
      return [
        "<!DOCTYPE html>\n<html>\n<head>\n",
        `<meta charset="utf-8">\n<title>${escapeHtml(title)}</title>\n`,
        `<style>\n${css.join("\n")}\n</style>\n</head>\n<body>\n<pre>\n`,
        ...out,
        "</pre>\n</body>\n</html>\n",
      ].join("");
    },
  };
}
