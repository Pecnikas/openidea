import type { Page } from "@playwright/test";
import { expect, stubDesktop, test } from "./fixtures";

const PATH = "/dev/acme-api/src/server.ts";

/** Two servers, one code of each already seen, and a file with a problem of both. */
async function setUp(page: Page) {
  await page.evaluate(async (path) => {
    const backend = "/src/editor/core/backend.ts";
    (await import(/* @vite-ignore */ backend)).docBackend().files.set(path, "const a = 1;\nif (a == 2) run(a);\n");
    const service = "/src/workbench/contributions.ts";
    await (await import(/* @vite-ignore */ service)).editorService().openFile(path);
  }, PATH);
  await expect(page.locator(".cm-content")).toContainText("run(a)");
  await stubDesktop(page);
  await page.evaluate(async (path) => {
    const problem = (server: string, code: string, message: string, line: number) => ({
      range: { start: { line, col: 0 }, end: { line, col: 5 } },
      severity: "warning" as const,
      message,
      source: server,
      server,
      code,
      unnecessary: false,
      deprecated: false,
    });
    const problems = [
      problem("eslint", "eqeqeq", "Expected '===' and instead saw '=='.", 1),
      problem("vtsls", "2304", "Cannot find name 'run'.", 1),
    ];
    const inspections = "/src/platform/inspections.ts";
    const { noteDiagnosticCodes } = await import(/* @vite-ignore */ inspections);
    for (const p of problems) noteDiagnosticCodes(p.server, [p]);
    window.__ipc.handlers.languages = () => [
      { id: "typescript", name: "TypeScript", extensions: ["ts"], languageServers: ["vtsls", "eslint"] },
      { id: "plaintext", name: "Plain Text", extensions: ["txt"], languageServers: [] },
    ];
    window.__ipc.handlers.inspect_code = ({ onEvent }) => {
      window.__ipc.send(onEvent, { type: "started", total: 1 });
      window.__ipc.send(onEvent, {
        type: "file",
        done: 1,
        file: { path, relPath: "src/server.ts", diagnostics: problems },
      });
      window.__ipc.send(onEvent, {
        type: "done",
        summary: { files: 1, problems: 2, skipped: 0, failed: 0, cancelled: false, elapsedMs: 30 },
      });
    };
  }, PATH);
}

async function run(page: Page, action: string) {
  await page.evaluate(async (action) => {
    const actions = "/src/platform/actions.ts";
    if (!(await (await import(/* @vite-ignore */ actions)).executeAction(action))) throw Error(action);
  }, action);
}

test("runs one inspection over a scope from the keyboard", async ({ workbench: page }) => {
  await setUp(page);
  await run(page, "analyze.runInspectionByName");
  const popup = page.getByRole("dialog", { name: "Run Inspection by Name" });
  await expect(popup.getByRole("option")).toHaveText([/^eslint/, /^eslint eqeqeq/, /^vtsls/, /^vtsls 2304/]);
  await expect(popup.getByRole("textbox", { name: "Filter inspections" })).toBeFocused();

  // The description filters too.
  await page.keyboard.type("cannot find name");
  await expect(popup.getByRole("option")).toHaveText([/^vtsls 2304/]);
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.type("nothing like this");
  await expect(popup.getByText("No inspections match.")).toBeVisible();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.type("eqeq");
  await expect(popup.getByRole("option")).toHaveCount(1);
  await page.keyboard.press("Enter");
  await expect(popup).toBeHidden();

  const dialog = page.getByRole("dialog", { name: "Specify Inspection Scope" });
  await expect(dialog.getByText("eslint eqeqeq", { exact: true })).toBeVisible();
  await expect(dialog.locator(":focus")).toHaveCount(1);
  await page.keyboard.press("Enter");
  await expect(dialog).toBeHidden();

  const results = page.getByRole("tree", { name: "Inspection results" });
  await expect(results.getByText("Expected '===' and instead saw '=='.")).toBeVisible();
  await expect(results.getByText("Cannot find name 'run'.")).toHaveCount(0);
  await expect(
    page.getByRole("status").filter({ hasText: "eslint eqeqeq · Project: 1 problem in 1 file" }),
  ).toBeVisible();

  await page.getByRole("button", { name: "Rerun Inspection" }).click();
  await expect
    .poll(() => page.evaluate(() => window.__ipc.calls.filter((c) => c.cmd === "inspect_code").length))
    .toBe(2);
  await expect(results.getByText("Expected '===' and instead saw '=='.")).toBeVisible();
  await expect(results.getByText("Cannot find name 'run'.")).toHaveCount(0);

  await run(page, "analyze.inspectFile");
  await expect(results.getByText("Cannot find name 'run'.")).toBeVisible();
});

test("closing the list or the scope dialog returns to the editor", async ({ workbench: page }) => {
  await setUp(page);
  const editor = page.locator(".cm-content");
  await editor.focus();
  await run(page, "analyze.runInspectionByName");
  const popup = page.getByRole("dialog", { name: "Run Inspection by Name" });
  await expect(popup).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(popup).toBeHidden();
  await expect(editor).toBeFocused();

  await run(page, "analyze.runInspectionByName");
  await popup.getByRole("option", { name: /^vtsls 2304/ }).click();
  const dialog = page.getByRole("dialog", { name: "Specify Inspection Scope" });
  await expect(dialog.getByText("vtsls 2304", { exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  await expect(editor).toBeFocused();
  expect(await page.evaluate(() => window.__ipc.calls.some((c) => c.cmd === "inspect_code"))).toBe(false);
});

test("the list fits a narrow window", async ({ workbench: page }) => {
  await setUp(page);
  await page.setViewportSize({ width: 400, height: 640 });
  await run(page, "analyze.runInspectionByName");
  const popup = page.getByRole("dialog", { name: "Run Inspection by Name" });
  const box = (await popup.boundingBox())!;
  expect(box.x).toBeGreaterThanOrEqual(0);
  expect(box.x + box.width).toBeLessThanOrEqual(400);
  const list = popup.getByRole("listbox", { name: "Inspections" });
  expect(await list.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(1);
});
