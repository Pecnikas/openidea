import type { Page } from "@playwright/test";
import { expect, ipcCalls, openFromTree, stubDesktop, test } from "./fixtures";

const RESULTS = { name: "Inspection results" };

/** ruff is off in the profile; every run reports two ruff problems and one of another server. */
async function setUp(page: Page) {
  const editor = await openFromTree(page, "README.md");
  await editor.locator(".cm-content").click();
  await stubDesktop(page);
  await page.evaluate(async () => {
    const [inspections, store] = ["/src/platform/inspections.ts", "/src/platform/project.ts"];
    const { noteDiagnosticCodes } = await import(/* @vite-ignore */ inspections);
    const { useProject } = await import(/* @vite-ignore */ store);
    const problem = (server: string, line: number, code: string, message: string) => ({
      range: { start: { line, col: 0 }, end: { line, col: 9 } },
      severity: "error",
      source: server === "ruff" ? "Ruff" : server,
      server,
      code,
      message,
      unnecessary: false,
      deprecated: false,
    });
    const reported = [
      problem("ruff", 0, "F401", "`os` imported but unused"),
      problem("ruff", 4, "E501", "Line too long (104 > 88)"),
      problem("basedpyright", 7, "reportMissingImports", 'Import "requests" could not be resolved'),
    ];
    for (const d of reported) noteDiagnosticCodes(d.server, [d]);
    useProject.setState({
      settings: {
        ...useProject.getState().settings,
        inspections: {
          default: { "lsp:ruff": { enabled: false }, "lsp:ruff:F401": { enabled: false, severity: "warning" } },
        },
      } as never,
    });
    window.__ipc.handlers.languages = () => [
      { id: "python", name: "Python", languageServers: ["basedpyright", "ruff"] },
      { id: "typescript", name: "TypeScript", languageServers: ["typescript-language-server"] },
    ];
    window.__ipc.handlers.inspect_code = ({ onEvent, server }) => {
      const diagnostics = reported.filter((d) => !server || d.server === server);
      const file = { path: "/dev/acme-api/tools/report.py", relPath: "tools/report.py", diagnostics };
      window.__ipc.send(onEvent, { type: "started", total: 1 });
      window.__ipc.send(onEvent, { type: "file", done: 1, file });
      window.__ipc.send(onEvent, {
        type: "done",
        summary: { files: 1, problems: diagnostics.length, skipped: 6, failed: 0, cancelled: false, elapsedMs: 30 },
      });
      return null;
    };
  });
  return editor.locator(".cm-content");
}

const run = (page: Page, action: string) =>
  page.evaluate(async (action) => {
    const actions = "/src/platform/actions.ts";
    void (await import(/* @vite-ignore */ actions)).executeAction(action);
  }, action);

test("an inspection chosen by name runs from the keyboard although the profile has it off", async ({
  workbench: page,
}) => {
  await setUp(page);
  await page.keyboard.press("Meta+Shift+a");
  await page.keyboard.type("run inspection by name");
  await expect(page.getByRole("option", { name: /Run Inspection by Name/ })).toBeVisible();
  await page.keyboard.press("Enter");

  const picker = page.getByRole("dialog", { name: "Run Inspection by Name" });
  const options = picker.getByRole("option");
  await expect(picker.getByRole("textbox", { name: "Search inspections" })).toBeFocused();
  await expect(options).toHaveCount(6);
  await page.keyboard.type("ruff");
  await expect(options).toHaveCount(3);
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await expect(picker.getByRole("option", { selected: true })).toContainText("ruff F401");
  await page.keyboard.press("Enter");

  const scope = page.getByRole("dialog", { name: "Run Inspection 'ruff F401'" });
  await expect(scope.getByRole("radio", { name: "Whole project" })).toBeChecked();
  await expect(scope.getByRole("button", { name: "Inspection profile" })).toBeHidden();
  await page.keyboard.press("Enter");
  await expect(scope).toBeHidden();

  const results = page.getByRole("tree", RESULTS);
  const status = page.getByRole("status").filter({ hasText: "ruff F401" });
  await expect(status).toHaveText("ruff F401 · Project: 1 problem in 1 file, 6 not checked by ruff");
  await expect(results.getByText("Ruff(F401)")).toBeVisible();
  await expect(results.getByText("E501")).toHaveCount(0);

  await page.getByRole("button", { name: "Rerun Inspection" }).click();
  await expect.poll(async () => (await ipcCalls(page, "inspect_code")).length).toBe(2);
  await expect(status).toContainText("1 problem in 1 file");

  // Inspect Code… runs the whole profile again: ruff is off in it.
  await run(page, "analyze.inspectCode");
  await page.getByRole("dialog", { name: "Specify Inspection Scope" }).getByRole("button", { name: "Analyze" }).click();
  await expect(results.getByText(/reportMissingImports/)).toBeVisible();
  await expect(results.getByText(/Ruff/)).toHaveCount(0);
  const calls = await ipcCalls(page, "inspect_code");
  expect(calls.map((c) => c.server)).toEqual(["ruff", "ruff", null]);
  expect(calls[1]!.scope).toEqual(calls[0]!.scope);
  expect(await ipcCalls(page, "settings_set")).toEqual([]);
});

test("Escape in either step cancels and returns the focus to the editor", async ({ workbench: page }) => {
  const content = await setUp(page);
  await content.focus();
  await run(page, "analyze.runInspection");
  const picker = page.getByRole("dialog", { name: "Run Inspection by Name" });
  await expect(picker).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(picker).toBeHidden();
  await expect(content).toBeFocused();

  await run(page, "analyze.runInspection");
  await expect(picker).toBeVisible();
  await page.keyboard.press("Enter");
  const scope = page.getByRole("dialog", { name: /^Run Inspection '/ });
  await expect(scope).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(scope).toBeHidden();
  await expect(content).toBeFocused();
  expect(await ipcCalls(page, "inspect_code")).toEqual([]);
});
