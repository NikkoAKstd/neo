import { describe, expect, it } from "vitest";
import { goodShare, MIN_RATINGS } from "./ratingTotals";

describe("goodShare", () => {
  it("says nothing below the minimum", () => expect(goodShare({ count: MIN_RATINGS - 1, good: 4 })).toBeNull());
  it("rounds the share of good answers", () => expect(goodShare({ count: 6, good: 4 })).toBe(67));
});
