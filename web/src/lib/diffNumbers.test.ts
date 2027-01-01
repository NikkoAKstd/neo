import { describe, expect, it } from "vitest";
import { diffNumbers } from "./diffNumbers";

describe("diffNumbers", () => {
  it("numbers both sides from the hunk headers", () => {
    const diff = ["--- a/x", "+++ b/x", "@@ -9,3 +9,3 @@ fn main()", " a", "--- b", "+++ c", " d", "\\ No newline at end of file", "@@ -40 +40 @@", "-e", "+f"];
    expect(diffNumbers(diff)).toEqual(["     ", "     ", "     ", " 9  9", "10   ", "   10", "11 11", "     ", "     ", "40   ", "   40"]);
  });

  it("gives nothing without a hunk header", () => {
    expect(diffNumbers(["+added", "-removed"])).toBeNull();
  });
});
