import { expect, it } from "vitest";
import { inspectionChoices, matchesInspection } from "./runByName";

const languages = [
  { name: "Python", servers: ["ruff", "basedpyright"] },
  { name: "TypeScript", servers: ["typescript-language-server"] },
  { name: "JavaScript", servers: ["typescript-language-server"] },
  { name: "Markdown", servers: [] },
];
const seen = [
  { producer: "ruff", code: "F401", source: "Ruff", sample: "`os` imported but unused" },
  { producer: "ruff", code: "E501", source: "Ruff", sample: "Line too long" },
  { producer: "custom-ls", code: "X1", source: "custom", sample: "" },
  { producer: "phpstan", code: "return.type", source: "PHPStan", sample: "" },
  { producer: "spelling", code: "typo", source: "", sample: "" },
  { producer: "plugin:acme.license", code: "missing-header", source: "", sample: "" },
];
const choices = inspectionChoices(languages, seen, [
  { "lsp:ruff:UP045": { enabled: false }, "builtin:spelling": { enabled: false } },
]);

it("lists each language server once with its codes, without plugins or the IDE's own checks", () => {
  expect(choices.map((c) => c.inspection.label)).toEqual([
    "basedpyright",
    "custom-ls",
    "custom-ls X1",
    "ruff",
    "ruff E501",
    "ruff F401",
    "ruff UP045",
    "typescript-language-server",
  ]);
  expect(choices.find((c) => c.inspection.label === "ruff F401")!.inspection).toEqual({
    id: "lsp:ruff:F401",
    server: "ruff",
    code: "F401",
    label: "ruff F401",
  });
  expect(choices.at(-1)!.description).toBe("All problems in TypeScript, JavaScript files");
});

it("filters by server, code and description", () => {
  const found = (query: string) => choices.filter((c) => matchesInspection(c, query)).map((c) => c.inspection.label);
  expect(found("RUFF")).toEqual(["ruff", "ruff E501", "ruff F401", "ruff UP045"]);
  expect(found("f401")).toEqual(["ruff F401"]);
  expect(found("imported unused")).toEqual(["ruff F401"]);
  expect(found("ruff long")).toEqual(["ruff E501"]);
  expect(found("nothing")).toEqual([]);
});
