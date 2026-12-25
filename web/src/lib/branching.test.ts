import { describe, expect, it } from "vitest";
import { branchCount } from "./branching";

const rows = [
  { role: "system", content: "règles" },
  { role: "user", content: "q1" },
  { role: "assistant", content: "", },
  { role: "tool", content: "out" },
  { role: "assistant", content: "réponse 1" },
  { role: "user", content: "q2" },
  { role: "assistant", content: "réponse 2" },
];

describe("branchCount", () => {
  it("counts the non-system messages up to and including the answer", () => {
    expect(branchCount(rows, 0, "réponse 1")).toBe(4);
    expect(branchCount(rows, 1, "réponse 2")).toBe(6);
  });
  it("ignores empty tool-call messages when ranking answers", () => {
    expect(branchCount(rows, 0, "réponse 1")).toBe(4);
  });
  it("refuses when the text differs or the answer does not exist", () => {
    expect(branchCount(rows, 0, "autre chose")).toBeNull();
    expect(branchCount(rows, 2, "x")).toBeNull();
  });
  it("tolerates surrounding whitespace", () => {
    expect(branchCount(rows, 1, "  réponse 2\n")).toBe(6);
  });
});
