import { describe, expect, it } from "vitest";
import { buckets, ticked } from "./daily";

const now = Date.parse("2026-12-23T10:00:00Z");
const d = (day: string, n = 1) => ({ day, n });

describe("buckets", () => {
  it("gives one bar per day of the period, empty days included, today last", () => {
    const b = buckets([d("2026-12-21")], 7, now);
    expect(b.map((x) => x.key)).toEqual(["2026-12-17", "2026-12-18", "2026-12-19", "2026-12-20", "2026-12-21", "2026-12-22", "2026-12-23"]);
    expect(b.map((x) => x.days.length)).toEqual([0, 0, 0, 0, 1, 0, 0]);
    expect(b[4]!.label).toBe("21/12");
  });
  it("groups a year by week and loses nothing", () => {
    const all = Array.from({ length: 365 }, (_, i) => d(new Date(now - i * 86_400_000).toISOString().slice(0, 10)));
    const b = buckets(all, 365, now);
    expect(b.length).toBe(53);
    expect(b.reduce((s, x) => s + x.days.length, 0)).toBe(365);
  });
  it("keeps a day outside the period instead of dropping it", () => {
    const b = buckets([d("2026-12-10"), d("2026-12-24")], 7, now);
    expect(b.reduce((s, x) => s + x.days.length, 0)).toBe(2);
    expect(b.at(-1)!.key).toBe("2026-12-24");
  });
  it("labels at most eight bars, the last one always", () => {
    for (const n of [1, 7, 8, 30, 53, 90]) {
      const on = Array.from({ length: n }, (_, i) => ticked(i, n));
      expect(on.at(-1)).toBe(true);
      expect(on.filter(Boolean).length).toBeLessThanOrEqual(8);
    }
  });
});
