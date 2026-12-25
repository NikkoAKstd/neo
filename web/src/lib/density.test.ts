import { describe, expect, it } from "vitest";
import { DENSITIES, normalizeDensity } from "./density";

describe("density", () => {
  it("accepts only the three known values", () => {
    expect(normalizeDensity("compact")).toBe("compact");
    expect(normalizeDensity("comfort")).toBe("comfort");
    expect(normalizeDensity("normal")).toBe("normal");
    expect(normalizeDensity("huge")).toBe("normal");
    expect(normalizeDensity(undefined)).toBe("normal");
    expect(normalizeDensity(null)).toBe("normal");
  });
  it("lists them in order with a label each", () => {
    expect(DENSITIES.map((d) => d.id)).toEqual(["compact", "normal", "comfort"]);
    expect(DENSITIES.every((d) => d.label && d.hint)).toBe(true);
  });
});
