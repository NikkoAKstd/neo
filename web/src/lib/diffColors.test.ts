import { describe, expect, it } from "vitest";
import { diffColors } from "./diffColors";

const diff = [
  "diff --git a/x.rs b/x.rs",
  "--- a/x.rs",
  "+++ b/x.rs",
  "@@ -1,2 +1,2 @@",
  " // kept",
  '-let a = "<b>";',
  "+let a = 1;",
];

describe("diffColors", () => {
  it("colours the lines of a hunk by the language of the file, escaped", () => {
    const out = diffColors(diff);
    expect(out.slice(0, 4)).toEqual([null, null, null, null]);
    expect(out[4]).toContain("hljs-comment");
    expect(out[5]).toContain("&lt;b&gt;");
    expect(out[6]).toContain("hljs-keyword");
  });
  it("leaves an unknown language and a text without hunks as they are", () => {
    expect(diffColors(["+++ b/x.zzz", "@@ -0,0 +1 @@", "+let a"]).every((l) => l === null)).toBe(true);
    expect(diffColors(["- old", "+ new"]).every((l) => l === null)).toBe(true);
  });
  it("drops colours, not lines, on a very large diff", () => {
    const big = [...diff, ...Array.from({ length: 4000 }, () => "+let b = 2;")];
    const out = diffColors(big);
    expect(out).toHaveLength(big.length);
    expect(out.every((l) => l === null)).toBe(true);
  });
});
