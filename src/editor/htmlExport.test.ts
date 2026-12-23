import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { Text } from "@codemirror/state";
import { _provideCodePreview } from "@/editor/api";
import { languageDescriptionFor, languageLoads, languagesLoadedSince, loadSupport } from "@/editor/core/cm/languages";
import { previewExtensions } from "@/editor/core/cm/preview";
import { createHtmlRenderer, type HtmlRenderer, type HtmlSource } from "./htmlExport";

let renderer: HtmlRenderer;

beforeEach(async () => {
  _provideCodePreview((path) => previewExtensions(path, undefined));
  renderer = await createHtmlRenderer();
});
afterEach(() => {
  renderer.dispose();
  _provideCodePreview(null);
});

async function render(text: string, options: Partial<HtmlSource> = {}) {
  const html = await renderer.render(
    { path: "/p/a.ts", title: "a.ts", text, lineNumbers: false, ...options },
    () => true,
  );
  return { html: html!, page: new DOMParser().parseFromString(html!, "text/html") };
}

const codeOf = (page: Document) => page.querySelector("pre")!.textContent;
const numbersOf = (page: Document) => [...page.querySelectorAll<HTMLElement>("[data-n]")].map((n) => n.dataset.n);

describe("HTML export", () => {
  it("escapes the text and the title", async () => {
    const text = `const a = "</pre><script>alert(1)</script>" && b < c; // &amp; "q"\n`;
    const { html, page } = await render(text, { title: `</title><img src=x>&.ts` });
    expect(codeOf(page)).toBe(text);
    expect(page.title).toBe(`</title><img src=x>&.ts`);
    expect(html).not.toMatch(/<script|<img/);
  });

  it("needs no script and no other file", async () => {
    const { page } = await render("import a from 'https://example.com/x.js';\n", { lineNumbers: true });
    expect(page.querySelectorAll("script, link, img, iframe, [src], [href]")).toHaveLength(0);
    expect(page.querySelector("style")!.textContent).not.toMatch(/url\(|@import/);
    expect(page.querySelector("meta")!.getAttribute("charset")).toBe("utf-8");
  });

  it("gives tokens a class with a rule in the page", async () => {
    // Long enough after the renderer was made for CodeMirror to have cleaned its content.
    await new Promise((resolve) => setTimeout(resolve, 50));
    const { page } = await render(`const a = "text";`);
    const token = [...page.querySelectorAll("pre span")].find((e) => e.textContent === `"text"`)!;
    expect(page.querySelector("style")!.textContent).toContain(`.${token.className}{color:var(--syn-string)`);
  });

  it("numbers lines without adding the numbers to the text", async () => {
    const text = "\n/* one\ntwo */\n\nlet a;\n";
    const { page } = await render(text, { lineNumbers: true });
    expect(codeOf(page)).toBe(text);
    expect(numbersOf(page)).toEqual(["1", "2", "3", "4", "5"]);
    for (const n of page.querySelectorAll("[data-n]")) expect(n.textContent).toBe("");
    expect(numbersOf((await render(text)).page)).toEqual([]);
  });

  it("exports the selected parts with their real line numbers", async () => {
    const text = "let a;\nlet b;\nlet c;\nlet d;\n";
    const from = text.indexOf("b;");
    const { page } = await render(text, {
      lineNumbers: true,
      ranges: [
        { from, to: from + "b;\nlet".length },
        { from: text.indexOf("d"), to: text.indexOf("d") + 1 },
      ],
    });
    expect(codeOf(page)).toBe("b;\nlet\nd");
    expect(numbersOf(page)).toEqual(["2", "3", "4"]);
  });

  it("colours a selection that starts inside a token", async () => {
    const text = "/* one\ntwo */ let a;";
    const { page } = await render(text, { ranges: [{ from: text.indexOf("two"), to: text.length }] });
    const whole = await render(text);
    expect(codeOf(page)).toBe("two */ let a;");
    const rule = (p: Document) => {
      const cls = p.querySelector("pre span")!.className;
      return p
        .querySelector("style")!
        .textContent!.split("\n")
        .find((r) => r.startsWith(`.${cls}{`));
    };
    expect(rule(page)).toBe(rule(whole.page));
  });

  it("normalizes line breaks and keeps every line of a long text", async () => {
    expect(codeOf((await render("a\r\nb\rc")).page)).toBe("a\nb\nc");
    const long = Array.from({ length: 9000 }, (_, i) => `const n${i} = "${i}";`).join("\n");
    const { page } = await render(long, { text: Text.of(long.split("\n")), lineNumbers: true });
    expect(codeOf(page)).toBe(long);
    expect(numbersOf(page)).toHaveLength(9000);
    expect(numbersOf(page).at(-1)).toBe("9000");
  });

  it("colours the code blocks of Markdown, whose languages load during the parse", async () => {
    const { page } = await render('# T\n\n```python\ndef f(): return "x"\n```\n', { path: "/p/README.md" });
    expect([...page.querySelectorAll("pre span")].map((e) => e.textContent)).toContain("def");
  });

  it("notices a language that finished loading while the text was parsed", async () => {
    const mark = languageLoads();
    await loadSupport((await languageDescriptionFor("/p/a.rb"))!);
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(await languagesLoadedSince(mark)).toBe(true);
    expect(await languagesLoadedSince(languageLoads())).toBe(false);
  });

  it("writes text of an unknown type and empty text plainly", async () => {
    const { page } = await render("a <b>\n", { path: "/p/a.unknown" });
    expect(codeOf(page)).toBe("a <b>\n");
    expect(page.querySelectorAll("pre span")).toHaveLength(0);
    expect(codeOf((await render("", { lineNumbers: true })).page)).toBe("");
  });

  it("stops when cancelled", async () => {
    const source = { path: "/p/a.ts", title: "a.ts", text: "let a;", lineNumbers: false };
    expect(await renderer.render(source, () => false)).toBeNull();
  });

  it("leaves nothing in the document", async () => {
    await render("let a;");
    renderer.dispose();
    expect(document.querySelector(".cm-editor")).toBeNull();
    renderer = await createHtmlRenderer();
  });
});
