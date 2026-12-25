import { describe, expect, it } from "vitest";
import { MIN_TURNS, activeTurn, turnLabel } from "./turnmap";

describe("activeTurn", () => {
  const tops = [0, 400, 900, 2000];
  it("picks the last turn that has passed the top edge", () => {
    expect(activeTurn(tops, 0)).toBe(0);
    expect(activeTurn(tops, 300)).toBe(1);
    expect(activeTurn(tops, 800)).toBe(2);
    expect(activeTurn(tops, 5000)).toBe(3);
  });
  it("is 0 for an empty list or before the first turn", () => {
    expect(activeTurn([], 100)).toBe(0);
    expect(activeTurn([500], 0, 100)).toBe(0);
  });
  it("needs a few turns to be worth showing", () => {
    expect(MIN_TURNS).toBeGreaterThanOrEqual(3);
  });
});

describe("turnLabel", () => {
  it("collapses whitespace and shortens", () => {
    expect(turnLabel("  a\n\n b   c ")).toBe("a b c");
    expect(turnLabel("x".repeat(100))).toHaveLength(60);
    expect(turnLabel("   ")).toBe("(message vide)");
  });
});
