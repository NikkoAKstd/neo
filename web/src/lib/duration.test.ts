import { describe, expect, it } from "vitest";
import { fmtDuration } from "./duration";

describe("fmtDuration", () => {
  it("formats seconds, minutes and hours", () => {
    expect(fmtDuration(0)).toBe("0 s");
    expect(fmtDuration(44.6)).toBe("45 s");
    expect(fmtDuration(134)).toBe("2 min 14 s");
    expect(fmtDuration(120)).toBe("2 min 00 s");
    expect(fmtDuration(3900)).toBe("1 h 05 min");
  });
  it("never goes negative", () => {
    expect(fmtDuration(-5)).toBe("0 s");
  });
});
