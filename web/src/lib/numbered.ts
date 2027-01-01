// `read_file` answers with the lines of a file as `12|text`, between notes of its own. Split apart, so that the
// numbers stay in the margin and are never copied with the code. Tested in numbered.test.ts.

export type Numbered = { before: string; numbers: string; code: string; after: string };

const LINE = /^(\d+)\|(.*)$/;

export function numberedLines(text: string): Numbered | null {
  const lines = text.replace(/\n$/, "").split("\n");
  const first = lines.findIndex((l) => LINE.test(l));
  if (first < 0) return null;
  let last = first;
  while (last + 1 < lines.length && LINE.test(lines[last + 1]!)) last++;
  // Numbered lines that start again further down are not one file: shown as they are.
  if (lines.slice(last + 1).some((l) => LINE.test(l))) return null;
  const block = lines.slice(first, last + 1).map((l) => LINE.exec(l)!);
  return {
    before: lines.slice(0, first).join("\n"),
    numbers: block.map((m) => m[1]!).join("\n"),
    code: block.map((m) => m[2]!).join("\n"),
    after: lines.slice(last + 1).join("\n"),
  };
}
