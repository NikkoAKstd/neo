import { describe, expect, it } from "vitest";
import { cachedShare } from "./settings";

describe("cachedShare", () => {
  it("donne la part relue du cache, bornée à 100 %", () => {
    expect(cachedShare(1000, 874)).toBe(87);
    expect(cachedShare(10, 12)).toBe(100);
  });
  it("ne montre rien sans mesure", () => {
    expect(cachedShare(1000, 0)).toBeNull();
    expect(cachedShare(1000)).toBeNull();
    expect(cachedShare(0, 5)).toBeNull();
  });
});
