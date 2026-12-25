import { describe, expect, it } from "vitest";
import { entriesOf, entryDiff, fileOfTarget } from "./memory";

describe("entryDiff", () => {
  it("keeps, removes and adds entries", () => {
    const d = entryDiff("a\n§\nb\n§\nc", "a\n§\nbc");
    expect(d).toEqual([
      { text: "a", kind: "same" },
      { text: "b", kind: "removed" },
      { text: "c", kind: "removed" },
      { text: "bc", kind: "added" },
    ]);
  });
  it("reads entries separated by a § line", () => {
    expect(entriesOf("x\n§\n\n§\ny")).toEqual(["x", "y"]);
  });
  it("maps the target to its file", () => {
    expect(fileOfTarget("user")).toBe("USER.md");
    expect(fileOfTarget("memory")).toBe("MEMORY.md");
  });
});
