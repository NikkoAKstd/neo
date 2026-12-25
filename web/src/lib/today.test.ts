import { describe, expect, it } from "vitest";
import { localDay, longDate, tokensOn, whenLabel } from "./today";

// Dimanche 29 novembre 2026, 10:00 (heure locale).
const now = new Date(2026, 10, 29, 10, 0, 0);
const at = (d: number, h: number, m = 0) => new Date(2026, 10, d, h, m, 0).toISOString();

describe("whenLabel", () => {
  it("counts minutes then hours for today", () => {
    expect(whenLabel(at(29, 10, 12), now)).toBe("dans 12 min");
    expect(whenLabel(at(29, 13, 0), now)).toBe("dans 3 h");
    expect(whenLabel(at(29, 22, 30), now)).toBe("aujourd'hui 22:30");
  });
  it("names tomorrow, the week day, then the date", () => {
    expect(whenLabel(at(30, 8, 30), now)).toBe("demain 08:30");
    expect(whenLabel(new Date(2026, 11, 2, 9, 5, 0).toISOString(), now)).toBe("mer. 09:05");
    expect(whenLabel(new Date(2026, 11, 20, 18, 0, 0).toISOString(), now)).toBe("20/12 18:00");
  });
  it("flags late and immediate runs, and refuses garbage", () => {
    expect(whenLabel(at(29, 9, 0), now)).toBe("en retard");
    expect(whenLabel(at(29, 10, 0), now)).toBe("maintenant");
    expect(whenLabel(null, now)).toBeNull();
    expect(whenLabel("pas une date", now)).toBeNull();
  });
});

describe("dates and tokens", () => {
  it("formats the local day and the long date", () => {
    expect(localDay(now)).toBe("2026-11-29");
    expect(longDate(now)).toBe("dimanche 29 novembre");
  });
  it("finds the tokens of a day, zero when absent", () => {
    const daily = [{ day: "2026-11-28", input_tokens: 5, output_tokens: 2 }];
    expect(tokensOn(daily, "2026-11-28")).toEqual({ input: 5, output: 2 });
    expect(tokensOn(daily, "2026-11-29")).toEqual({ input: 0, output: 0 });
  });
});
