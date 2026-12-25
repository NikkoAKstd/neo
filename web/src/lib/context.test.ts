import { describe, expect, it } from "vitest";
import { arcLength, contextAdvice, contextTone } from "./context";

describe("context", () => {
  it("has three tones with 70 and 85 as thresholds", () => {
    expect(contextTone(0)).toBe("ok");
    expect(contextTone(69.9)).toBe("ok");
    expect(contextTone(70)).toBe("warn");
    expect(contextTone(84)).toBe("warn");
    expect(contextTone(85)).toBe("hot");
    expect(contextTone(100)).toBe("hot");
  });
  it("advises according to the tone", () => {
    expect(contextAdvice(10)).toMatch(/place/);
    expect(contextAdvice(75)).toMatch(/Compresser/);
    expect(contextAdvice(90)).toMatch(/Presque plein/);
  });
  it("measures the arc", () => {
    expect(arcLength(0, 10)).toBe(0);
    expect(arcLength(100, 10)).toBeCloseTo(2 * Math.PI * 10);
    expect(arcLength(150, 10)).toBeCloseTo(2 * Math.PI * 10);
    expect(arcLength(50, 10)).toBeCloseTo(Math.PI * 10);
  });
});
