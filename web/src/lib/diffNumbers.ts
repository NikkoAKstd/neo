// The real line numbers of a unified diff, before and after, read from its hunk headers. Tested in diffNumbers.test.ts.

const HUNK = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/;

/** What goes in the margin of each line (same width everywhere), or `null` for a diff without hunk headers. */
export function diffNumbers(lines: string[]): string[] | null {
  const rows: [string, string][] = [];
  let [a, b, leftA, leftB] = [0, 0, 0, 0];
  let seen = false;
  for (const line of lines) {
    const h = HUNK.exec(line);
    if (h) {
      seen = true;
      [a, leftA, b, leftB] = [Number(h[1]), Number(h[2] ?? 1), Number(h[3]), Number(h[4] ?? 1)];
      rows.push(["", ""]);
    } else if (line.startsWith("\\") || (leftA <= 0 && leftB <= 0)) {
      rows.push(["", ""]); // file headers, « no newline at end of file »
    } else if (line.startsWith("+")) {
      rows.push(["", String(b++)]);
      leftB--;
    } else if (line.startsWith("-")) {
      rows.push([String(a++), ""]);
      leftA--;
    } else {
      rows.push([String(a++), String(b++)]);
      leftA--;
      leftB--;
    }
  }
  if (!seen) return null;
  const width = Math.max(...rows.map(([x, y]) => Math.max(x.length, y.length)));
  return rows.map(([x, y]) => `${x.padStart(width)} ${y.padStart(width)}`);
}
