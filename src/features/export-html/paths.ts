/** Where exported pages go: `<output directory>/<path below the exported items' common folder>.html`. */
import { isAbsolutePath, ipcPath } from "@/platform/paths";
import { basename, dirname } from "@/platform/project";

/** `path` without `.`, `..` and repeated or trailing slashes. */
function normalized(path: string): string {
  const root = /^(?:\/\/[^/]+\/[^/]+|[A-Za-z]:|)(?=\/|$)/.exec(path)?.[0] ?? "";
  const out: string[] = [];
  for (const segment of path.slice(root.length).split("/")) {
    if (segment === "..") out.pop();
    else if (segment && segment !== ".") out.push(segment);
  }
  return `${root}/${out.join("/")}`;
}

/** The directory `typed` names: absolute, or relative to `root`; null when it names none. */
export function resolveDirectory(typed: string, root: string | null): string | null {
  const value = ipcPath(typed.trim());
  if (!value) return null;
  if (isAbsolutePath(value)) return normalized(value.replace(/\\/g, "/"));
  return root ? normalized(`${root}/${value}`) : null;
}

export const joinPath = (dir: string, name: string) => (dir.endsWith("/") ? dir + name : `${dir}/${name}`);

/** `path` below `dir`, or null outside it. */
export function below(path: string, dir: string): string | null {
  const prefix = dir.endsWith("/") ? dir : `${dir}/`;
  return path.startsWith(prefix) && path.length > prefix.length ? path.slice(prefix.length) : null;
}

/** The deepest folder holding every path; "" when they share none (Windows drives). */
export function commonFolder(paths: readonly string[]): string {
  let folder = dirname(paths[0]!);
  while (!paths.every((p) => below(p, folder) !== null)) {
    const parent = dirname(folder);
    if (parent === folder) return "";
    folder = parent;
  }
  return folder;
}

/** The page of `source`, which lies below `base`, in `out`. */
export function targetPath(source: string, base: string, out: string): string {
  const relative = (base && below(source, base)) || source.replace(/^([A-Za-z]):/, "$1");
  return joinPath(out, `${relative.replace(/^\/+/, "")}.html`);
}

/** The page of a document that is no file (library class, untitled): its name, made valid on every OS. */
export function virtualTargetPath(name: string, out: string): string {
  // oxlint-disable-next-line no-control-regex -- control characters are not allowed in Windows file names
  return joinPath(out, `${name.replace(/[\\/:*?"<>|\u0000-\u001f]/g, "_") || "document"}.html`);
}

/** `paths` without those inside another one. */
export function outermost(paths: readonly string[]): string[] {
  const unique = [...new Set(paths)];
  return unique.filter((p) => !unique.some((other) => below(p, other) !== null));
}

/** Whether `a` and `b` can name one file on a file system that ignores case. */
export const sameNameIgnoringCase = (a: string, b: string) => basename(a).toLowerCase() === basename(b).toLowerCase();
