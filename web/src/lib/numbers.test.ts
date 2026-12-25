import { expect, it } from "vitest";
import { decimal, typedNumber } from "./numbers";

it("reads what people type for a size or a price", () => {
  expect(typedNumber("128 000")).toBe(128000);
  expect(typedNumber("128\u202f000")).toBe(128000);
  expect(typedNumber("200k")).toBe(200000);
  expect(typedNumber("1,5 M")).toBe(1500000);
  expect(typedNumber("0,15")).toBe(0.15);
  expect(typedNumber("  ")).toBeNull();
});
it("tells a typo from an empty field", () => {
  expect(typedNumber("beaucoup")).toBeNaN();
  expect(typedNumber("-3")).toBeNaN();
});
it("never writes a negative zero", () => {
  expect(decimal(-0.0001, 2)).toBe("0,00");
  expect(decimal(4.25)).toMatch(/^4,[23]$/);
});
