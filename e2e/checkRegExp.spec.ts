import type { Page } from "@playwright/test";
import { expect, stubDesktop, test } from "./fixtures";

const file = "/dev/acme-api/routes.ts";

/** Opens a file with `literal` in it, the caret inside, and runs Check RegExp from ⌥↵. */
async function checkRegExp(page: Page, literal: string) {
  const text = `// Order routes\nexport const orderPath = ${literal};\nexport const half = total / 2 / count;\n`;
  await page.evaluate(
    async ({ file, text }) => {
      const backend = "/src/editor/core/backend.ts";
      (await import(/* @vite-ignore */ backend)).docBackend().files.set(file, text);
      const contributions = "/src/workbench/contributions.ts";
      await (await import(/* @vite-ignore */ contributions)).editorService().openFile(file, { focus: true });
    },
    { file, text },
  );
  const content = page.locator(".cm-editor .cm-content").first();
  await expect(content).toContainText("export const orderPath");
  await stubDesktop(page);
  await page.evaluate(() => {
    const extract = {
      title: "Extract to constant in enclosing scope",
      kind: "refactor.extract.constant",
      isPreferred: false,
      disabledReason: null,
      edit: null,
      command: null,
      data: null,
      server: 1,
    };
    window.__ipc.handlers.lsp_code_actions = () => [extract];
  });
  // The grammar and the language's intentions load with the first file of the language.
  await expect(content.locator(".cm-line").nth(1).locator("span").getByText(literal, { exact: true })).toBeVisible();
  await page.evaluate(async () => {
    const languages = "/src/editor/lsp/semantic/languages.ts";
    await (await import(/* @vite-ignore */ languages)).ensureLanguageSemantics("typescript");
  });
  await placeCaret(page, literal, 2);
  await page.keyboard.press("Alt+Enter");
  await expect(page.getByRole("option", { name: "Check RegExp" })).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Enter");
  const popup = page.getByRole("dialog", { name: "Check RegExp" });
  return {
    content,
    line: content.locator(".cm-line").nth(1),
    popup,
    expression: popup.getByLabel("Regular expression"),
    sample: popup.getByLabel("Sample text"),
    status: popup.getByRole("status"),
  };
}

/** Puts the caret `offset` characters after the start of `text`. */
async function placeCaret(page: Page, text: string, offset: number) {
  await page.evaluate(
    async ({ text, offset }) => {
      const api = "/src/editor/api.ts";
      const { view } = (await import(/* @vite-ignore */ api)).activeEditor();
      view.dispatch({ selection: { anchor: view.state.doc.toString().indexOf(text) + offset } });
      view.focus();
    },
    { text, offset },
  );
}

test("Check RegExp tries the literal on a sample and edits it as one undo step, from the keyboard", async ({
  workbench: page,
}) => {
  const { content, line, popup, expression, sample, status } = await checkRegExp(page, "/orders\\/\\d+/i");
  await expect(popup).toContainText("Flags: i");
  await expect(expression).toHaveValue("orders\\/\\d+");
  await expect(sample).toBeFocused();
  await page.keyboard.type("Orders/42");
  await expect(status).toHaveText("Matches the whole sample");
  await page.keyboard.type("/items");
  await expect(status).toHaveText("Matches only part of the sample");

  await page.keyboard.press("Shift+Tab");
  await expect(expression).toBeFocused();
  await page.keyboard.press("End");
  await page.keyboard.type("/items");
  await expect(status).toHaveText("Matches the whole sample");
  await expect(line).toHaveText("export const orderPath = /orders\\/\\d+\\/items/i;");

  // An invalid expression is explained and not written.
  await page.keyboard.type("(");
  await expect(status).toHaveText("Unterminated group");
  await expect(expression).toHaveAttribute("aria-invalid", "true");
  await expect(line).toHaveText("export const orderPath = /orders\\/\\d+\\/items/i;");

  await page.keyboard.press("Escape");
  await expect(popup).toHaveCount(0);
  await expect(content).toBeFocused();
  await page.keyboard.press("Meta+z");
  await expect(line).toHaveText("export const orderPath = /orders\\/\\d+/i;");
  await page.keyboard.press("Meta+Shift+z");
  await expect(line).toHaveText("export const orderPath = /orders\\/\\d+\\/items/i;");
});

test("a slow expression times out without freezing the window", async ({ workbench: page }) => {
  const { sample, status } = await checkRegExp(page, "/(a+)+b/");
  await page.evaluate(() => {
    const w = window as unknown as { longestGap: number };
    w.longestGap = 0;
    let last = performance.now();
    setInterval(() => {
      w.longestGap = Math.max(w.longestGap, performance.now() - last);
      last = performance.now();
    }, 10);
  });
  await sample.fill("a".repeat(40));
  await expect(status).toHaveText("Checking…");
  await expect(status).toHaveText("Timed out: the expression is too slow on this sample");
  expect(await page.evaluate(() => (window as unknown as { longestGap: number }).longestGap)).toBeLessThan(900);
  await sample.fill("aab");
  await expect(status).toHaveText("Matches the whole sample");
});

test("Check RegExp is not offered on a division", async ({ workbench: page }) => {
  const { popup } = await checkRegExp(page, "/a/");
  await page.keyboard.press("Escape");
  await expect(popup).toHaveCount(0);
  await placeCaret(page, "/ 2", 0);
  await page.keyboard.press("Alt+Enter");
  await expect(page.getByRole("option")).toHaveText(["Extract to constant in enclosing scope"]);
});
