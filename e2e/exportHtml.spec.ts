import type { Page } from "@playwright/test";
import { expect, ipcCalls, openFromTree, stubDesktop, test } from "./fixtures";

const ROOT = "/dev/acme-api";

/** The commands of an export over the sample project's in-memory files; pages go to `window.__pages`. */
async function stubFiles(page: Page) {
  await page.evaluate(async (root) => {
    const fsModule = "/src/features/project-tree/fs.ts";
    const { projectFs } = await import(/* @vite-ignore */ fsModule);
    (window as unknown as { __fs: unknown }).__fs = projectFs(root);
  }, ROOT);
  await stubDesktop(page);
  await page.evaluate(() => {
    const w = window as unknown as {
      __fs: { readDir(p: string): Promise<{ path: string; kind: string }[]>; delete(p: string): Promise<unknown> };
      __pages: Record<string, string>;
    };
    w.__pages = {};
    const parent = (path: string) => path.slice(0, path.lastIndexOf("/"));
    const missing = (path: string) => ({ kind: "notFound", message: `${path} not found`, detail: null });
    const readDir = async (path: string) => {
      const pages = Object.keys(w.__pages);
      const below = pages.filter((p) => p.startsWith(`${path}/`));
      const listed = await w.__fs.readDir(path).catch(() => {
        if (!below.length) throw missing(path);
        return [];
      });
      return [
        ...listed,
        ...below
          .filter((p) => parent(p) === path)
          .map((p) => ({ path: p, name: p.slice(path.length + 1), kind: "file", ignored: false, excluded: false })),
      ];
    };
    Object.assign(window.__ipc.handlers, {
      fs_read_dir: ({ path }: Record<string, unknown>) => readDir(path as string),
      fs_entry_kind: async ({ path }: Record<string, unknown>) => {
        const entry = (await readDir(parent(path as string))).find((e) => e.path === path);
        if (!entry) throw missing(path as string);
        return entry.kind;
      },
      fs_probe: ({ path }: Record<string, unknown>) => ({
        size: 20,
        binary: /\.(png|jar|ico)$/.test(path as string),
        tooLarge: false,
      }),
      fs_read_text: ({ path }: Record<string, unknown>) => `// ${path as string}\n`,
      fs_create_file_bytes: ({ path, data }: Record<string, unknown>) => {
        const bytes = Uint8Array.from(atob(data as string), (c) => c.charCodeAt(0));
        w.__pages[path as string] = new TextDecoder().decode(bytes);
        return null;
      },
      fs_delete_with_undo: ({ path }: Record<string, unknown>) => {
        delete w.__pages[path as string];
        return {};
      },
      web_url: ({ path }: Record<string, unknown>) => `http://localhost:63342${path as string}`,
      web_open: () => null,
    });
  });
}

const pagesOf = (page: Page) => page.evaluate(() => (window as unknown as { __pages: Record<string, string> }).__pages);

test("exports the selection with the editor's colours and line numbers that aren't copied", async ({
  workbench: page,
  context,
}) => {
  const editor = await openFromTree(page, "build.gradle.kts");
  await stubFiles(page);
  await editor.locator(".cm-content").click();
  await page.keyboard.press("Meta+Home");
  // From inside the first line on.
  for (const key of ["ArrowRight", "ArrowRight", "Shift+ArrowDown", "Shift+ArrowDown", "Shift+ArrowDown"])
    await page.keyboard.press(key);
  const editorState = await page.evaluate(async () => {
    const apiModule = "/src/editor/api.ts";
    const { activeEditor } = await import(/* @vite-ignore */ apiModule);
    const { view } = activeEditor();
    const { from, to } = view.state.selection.main;
    return {
      text: view.state.sliceDoc(from, to) as string,
      colors: [...view.contentDOM.querySelectorAll(".cm-line span")].map((e) => [
        e.textContent,
        getComputedStyle(e as Element).color,
      ]) as [string, string][],
      background: getComputedStyle(view.dom).backgroundColor,
    };
  });
  expect(editorState.text.split("\n")).toHaveLength(4);

  await page.keyboard.press("Meta+Shift+A");
  await page.keyboard.type("Export to HTML");
  await expect(page.getByRole("option", { name: /Export to HTML…/ }).first()).toBeVisible();
  await page.keyboard.press("Enter");
  const dialog = page.getByRole("dialog", { name: "Export to HTML", exact: true });
  await expect(dialog.getByRole("textbox", { name: "Output directory:" })).toBeFocused();
  await expect(dialog.getByRole("radio", { name: "Selected text" })).toBeChecked();
  await expect(dialog.getByRole("checkbox", { name: "Show line numbers" })).toBeChecked();
  await dialog.getByRole("checkbox", { name: "Open the result in the browser" }).check();
  await dialog.getByRole("textbox").press("Enter");
  await expect(dialog).toBeHidden();
  await expect.poll(() => ipcCalls(page, "web_open")).toHaveLength(1);
  // Focus goes back to where the user was.
  await expect(editor.locator(".cm-content")).toBeFocused();

  const target = `${ROOT}/exportToHTML/build.gradle.kts.html`;
  const html = (await pagesOf(page))[target]!;
  const exported = await context.newPage();
  const requests: string[] = [];
  exported.on("request", (r) => requests.push(r.url()));
  await exported.setContent(html);
  const result = await exported.evaluate(() => {
    getSelection()!.selectAllChildren(document.querySelector("pre")!);
    return {
      copied: getSelection()!.toString(),
      numbers: [...document.querySelectorAll("[data-n]")].map((e) => getComputedStyle(e, "::before").content),
      colors: [...document.querySelectorAll("pre span:not([data-n])")].map((e) => [
        e.textContent,
        getComputedStyle(e).color,
      ]) as [string, string][],
      background: getComputedStyle(document.documentElement).backgroundColor,
    };
  });
  expect(result.copied).toBe(editorState.text);
  expect(result.numbers).toEqual(['"1"', '"2"', '"3"', '"4"']);
  expect(result.background).toBe(editorState.background);
  const whole = result.colors.filter(([text]) => editorState.colors.some(([t]) => t === text));
  expect(whole.length).toBeGreaterThan(0);
  for (const token of whole) expect(editorState.colors).toContainEqual(token);
  expect(requests).toEqual([]);
});

test("exports a directory from the Project view and asks before overwriting", async ({ workbench: page }) => {
  await stubFiles(page);
  const src = page.getByRole("treeitem", { name: "src", exact: true });
  const exportSrc = async () => {
    await src.click({ button: "right" });
    await page.getByRole("menuitem", { name: "Export to HTML…" }).click();
    const dialog = page.getByRole("dialog", { name: "Export to HTML", exact: true });
    await expect(dialog.getByText("src", { exact: true })).toBeVisible();
    await dialog.getByRole("textbox", { name: "Output directory:" }).fill("docs/html");
    await expect(dialog.getByText(`${ROOT}/docs/html`)).toBeVisible();
    await page.keyboard.press("Enter");
  };
  await exportSrc();
  await expect(page.getByText(/^Exported \d+ files to/).first()).toBeVisible();
  const first = Object.keys(await pagesOf(page));
  expect(first.length).toBeGreaterThan(1);
  for (const path of first) expect(path).toMatch(/^\/dev\/acme-api\/docs\/html\/src\/.+\.html$/);

  await exportSrc();
  const question = page.getByRole("alertdialog").or(page.getByRole("dialog", { name: "Files Already Exist" }));
  await expect(question.first()).toContainText(`${first.length} files already exist in the output directory.`);
  await page.keyboard.press("Escape");
  await expect(question).toHaveCount(0);
  expect(await ipcCalls(page, "fs_delete_with_undo")).toHaveLength(0);

  await exportSrc();
  await question.first().getByRole("button", { name: "Overwrite", exact: true }).click();
  await expect.poll(() => ipcCalls(page, "fs_delete_with_undo")).toHaveLength(first.length);
  await expect.poll(async () => Object.keys(await pagesOf(page)).length).toBe(first.length);
});
