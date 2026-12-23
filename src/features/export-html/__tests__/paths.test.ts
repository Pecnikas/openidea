import { describe, expect, it } from "vitest";
import { commonFolder, outermost, resolveDirectory, targetPath, virtualTargetPath } from "../paths";

describe("export paths", () => {
  it("resolves the output directory against the project", () => {
    expect(resolveDirectory("/out//x/../y/", "/p")).toBe("/out/y");
    expect(resolveDirectory("docs/html", "/p")).toBe("/p/docs/html");
    expect(resolveDirectory("../html", "/p/a")).toBe("/p/html");
    expect(resolveDirectory("C:\\out\\x", "C:/p")).toBe("C:/out/x");
    expect(resolveDirectory("\\\\server\\share\\x", null)).toBe("//server/share/x");
    expect(resolveDirectory("  ", "/p")).toBeNull();
    expect(resolveDirectory("html", null)).toBeNull();
  });

  it("finds the common folder", () => {
    expect(commonFolder(["/p/src/a.ts"])).toBe("/p/src");
    expect(commonFolder(["/p/src/a.ts", "/p/srcs/b.ts"])).toBe("/p");
    expect(commonFolder(["/a/x", "/b/y"])).toBe("/");
    expect(commonFolder(["C:/p/a.ts", "C:/q/b.ts"])).toBe("C:");
    expect(commonFolder(["C:/a.ts", "D:/b.ts"])).toBe("");
  });

  it("names pages after the whole file name, so that a.ts and a.js differ", () => {
    expect(targetPath("/p/src/a.ts", "/p", "/out")).toBe("/out/src/a.ts.html");
    expect(targetPath("/a/x.ts", "/", "/out")).toBe("/out/a/x.ts.html");
    expect(targetPath("D:/b.ts", "", "C:/out")).toBe("C:/out/D/b.ts.html");
    expect(virtualTargetPath('a/b:"c"', "/out")).toBe("/out/a_b__c_.html");
  });

  it("drops items inside other selected items", () => {
    expect(outermost(["/p/src", "/p/src/a.ts", "/p/src2", "/p/src"])).toEqual(["/p/src", "/p/src2"]);
  });
});
