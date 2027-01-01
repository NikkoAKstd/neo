import { describe, expect, it } from "vitest";
import { numberedLines } from "./numbered";

describe("numberedLines", () => {
  it("separates the numbers from the code and keeps the notes", () => {
    expect(numberedLines("11|fn a() {\n12|    b | c\n13|}\n[truncated: call again with offset=14]\n")).toEqual({
      before: "",
      numbers: "11\n12\n13",
      code: "fn a() {\n    b | c\n}",
      after: "[truncated: call again with offset=14]",
    });
  });
  it("leaves any other text alone", () => {
    expect(numberedLines("src/\nfile (3 bytes)")).toBeNull();
    expect(numberedLines("1|a\n--\n1|b")).toBeNull();
  });
});
