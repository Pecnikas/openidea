// Dumps the web's built-in live templates, surrounders and postfix templates as JSON.
// usage: node gen_templates.mjs <repo root> > templates.json
import { cpSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const root = process.argv[2];
const work = mkdtempSync(join(tmpdir(), "tpl-"));
for (const [from, to] of [
  ["live/model.ts", "live/model.ts"],
  ["live/builtins.ts", "live/builtins.ts"],
  ["live/surrounders.ts", "live/surrounders.ts"],
  ["postfix/model.ts", "postfix/model.ts"],
]) {
  const out = join(work, to);
  cpSync(join(root, "src/features/templates", from), out, { recursive: true });
  const src = readFileSync(out, "utf8")
    .replace(/^import \{ syntaxTree \}.*$/m, "")
    .replace(/from "(\.\.?\/[^"]+)"/g, 'from "$1.ts"');
  writeFileSync(out, src);
}
const load = (f) => import(pathToFileURL(join(work, f)).href);
const { BUILTIN_TEMPLATES } = await load("live/builtins.ts");
const { POSTFIX_TEMPLATES } = await load("postfix/model.ts");
const sur = await load("live/surrounders.ts");
const languages = ["java", "kotlin", "python", "go", "zig", "rust", "typescript", "typescriptreact", "javascript",
  "javascriptreact", "vue", "svelte", "c", "cpp", "csharp", "swift", "scala", "dart", "php", "objective-c"];
const surrounders = {};
for (const l of languages) {
  const all = new Map();
  for (const sel of [{ lines: true, inline: false }, { lines: false, inline: true }])
    for (const s of sur.surroundersFor(l, sel)) all.set(s.id, s);
  if (all.size) surrounders[l] = [...all.values()];
}
process.stdout.write(JSON.stringify({ live: BUILTIN_TEMPLATES, postfix: POSTFIX_TEMPLATES, surrounders }, null, 1) + "\n");
