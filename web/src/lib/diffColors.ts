// The colours of each file's language inside a unified diff. Tested in diffColors.test.ts.

import { highlight, viewKind } from "./highlight";

/** Beyond this, colours are dropped, not lines. */
const MAX_LINES = 3000;
const MAX_LINE = 2000;

const langOf = (path: string): string | null => {
  const k = viewKind(path);
  return k.kind === "code" ? k.lang : "markdown";
};

/**
 * For each line, the escaped HTML of what follows its `+`, `-` or space, or `null` to show it as it is. Each line
 * is coloured on its own: a comment or a string over several lines is not followed.
 */
export function diffColors(lines: string[]): (string | null)[] {
  let lang: string | null = null;
  let inHunk = false;
  const colour = lines.length <= MAX_LINES;
  return lines.map((line) => {
    if (line.startsWith("@@")) {
      inHunk = true;
      return null;
    }
    if (line.startsWith("diff --git ")) inHunk = false;
    const head = !inHunk && /^(?:\+\+\+|---) (?:[ab]\/)?([^\t]+)/.exec(line);
    if (head) {
      // A deleted file only names itself on the "---" side.
      if (head[1] !== "/dev/null") lang = langOf(head[1]!.replace(/ \((?:checkpoint|current)\)$/, ""));
      return null;
    }
    if (!colour || !inHunk || line.length > MAX_LINE || !/^[+\- ]/.test(line)) return null;
    return highlight(line.slice(1), lang);
  });
}
