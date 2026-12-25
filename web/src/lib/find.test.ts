import { describe, expect, it } from "vitest";
import { findMatches, foldText } from "./find";

describe("findMatches", () => {
  it("is case and accent insensitive with indices of the original text", () => {
    const text = "Été chaud. Le été suivant, ÉTÉ.";
    expect(findMatches(text, "ete")).toEqual([0, 14, 27]);
    expect(foldText(text)).toHaveLength(text.length);
  });
  it("does not overlap and ignores too-short or empty queries", () => {
    expect(findMatches("aaaa", "aa")).toEqual([0, 2]);
    expect(findMatches("abc", "a")).toEqual([]);
    expect(findMatches("abc", "  ")).toEqual([]);
  });
  it("finds nothing in unrelated text", () => {
    expect(findMatches("bonjour", "xyz")).toEqual([]);
  });
  it("keeps one character per character for composed text", () => {
    const t = "Café déjà — ça va";
    expect(foldText(t)).toHaveLength(t.length);
    expect(findMatches(t, "deja")).toEqual([5]);
    expect(findMatches(t, "ca va")).toEqual([12]);
  });
});
