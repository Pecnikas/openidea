import { describe, expect, it } from "vitest";
import type { Diagnostic } from "@/platform/ipc";
import { applyProfileMixed, type SeenCode } from "@/platform/inspections";
import { inspectionChoices, reportedBy, withInspectionOn } from "./inspectionByName";

const diag = (server: string, code: string | null, source = server): Diagnostic => ({
  range: { start: { line: 0, col: 0 }, end: { line: 0, col: 1 } },
  severity: "warning",
  message: `${server} ${code}`,
  source,
  server,
  code,
  unnecessary: false,
  deprecated: false,
});
const seen = (producer: string, code: string, source = "", sample = ""): SeenCode => ({
  producer,
  code,
  source,
  sample,
});

const eslint = { id: "lsp:eslint", name: "eslint", producer: "eslint" };
const unusedVars = { id: "lsp:eslint:no-unused-vars", name: "eslint no-unused-vars", producer: "eslint" };

describe("the inspections to choose from", () => {
  const languages = [
    { name: "TypeScript", servers: ["vtsls", "eslint"] },
    { name: "JavaScript", servers: ["vtsls", "eslint"] },
    { name: "Plain Text", servers: [] },
  ];

  it("lists each server once with its languages, followed by its codes", () => {
    const choices = inspectionChoices(languages, [
      seen("vtsls", "10005", "ts", "';' expected."),
      seen("vtsls", "2322", "ts", "Type 'string' is not assignable to type 'number'."),
      seen("eslint", "no-unused-vars", "eslint", "'x' is never used."),
    ]);
    expect(choices.map((c) => [c.id, c.name, c.detail])).toEqual([
      ["lsp:eslint", "eslint", "TypeScript, JavaScript"],
      ["lsp:eslint:no-unused-vars", "eslint no-unused-vars", "'x' is never used."],
      ["lsp:vtsls", "vtsls", "TypeScript, JavaScript"],
      ["lsp:vtsls:2322", "vtsls 2322", "Type 'string' is not assignable to type 'number'."],
      ["lsp:vtsls:10005", "vtsls 10005", "';' expected."],
    ]);
  });

  it("leaves out what Inspect Code cannot run: the IDE's own checks, plugins, servers no longer configured", () => {
    const choices = inspectionChoices(languages, [
      seen("build", "E0308"),
      seen("phpstan", "return.type"),
      seen("plugin:acme.lint", "acme-1"),
      seen("tslint", "semicolon"),
    ]);
    expect(choices.map((c) => c.id)).toEqual(["lsp:eslint", "lsp:vtsls"]);
  });
});

it("tells a code's problems from others of its server and from the same code of another server", () => {
  expect(reportedBy(unusedVars, diag("eslint", "no-unused-vars"))).toBe(true);
  expect(reportedBy(unusedVars, diag("eslint", "eqeqeq"))).toBe(false);
  expect(reportedBy(unusedVars, diag("eslint", null))).toBe(false);
  expect(reportedBy(unusedVars, diag("biome", "no-unused-vars"))).toBe(false);
  expect(reportedBy(eslint, diag("eslint", "eqeqeq"))).toBe(true);
  expect(reportedBy(eslint, diag("eslint", null))).toBe(true);
  expect(reportedBy(eslint, diag("vtsls", "2322", "eslint"))).toBe(false);
});

describe("an inspection the profile has off", () => {
  it("runs when its code or its server is off, at the severity the profile sets", () => {
    const profile = {
      "lsp:eslint": { enabled: false },
      "lsp:eslint:no-unused-vars": { enabled: false, severity: "error" as const },
    };
    const [d] = applyProfileMixed(withInspectionOn(profile, unusedVars), [diag("eslint", "no-unused-vars")]);
    expect(d!.severity).toBe("error");
    expect(profile["lsp:eslint"].enabled).toBe(false);
  });

  it("keeps the codes turned off one by one out of a run of their server", () => {
    const profile = { "lsp:eslint": { enabled: false }, "lsp:eslint:eqeqeq": { enabled: false } };
    const kept = applyProfileMixed(withInspectionOn(profile, eslint), [
      diag("eslint", "eqeqeq"),
      diag("eslint", "no-unused-vars"),
    ]);
    expect(kept.map((d) => d.code)).toEqual(["no-unused-vars"]);
  });
});
