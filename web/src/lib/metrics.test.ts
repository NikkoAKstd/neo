import { describe, expect, it } from "vitest";
import { buildSeries, formatValue, modelNames, supportsDays } from "./metrics";
import type { Usage } from "./settings";

const usage: Usage = {
  period_days: 7,
  totals: { total_input: 0, total_output: 0, total_api_calls: 0, total_sessions: 0, total_estimated_cost: 0, total_actual_cost: 0 },
  daily: [
    { day: "2026-11-28", input_tokens: 1000, output_tokens: 200, sessions: 2 },
    { day: "2026-11-29", input_tokens: 3000, output_tokens: 500, sessions: 5 },
  ],
  by_model: [
    { model: "mini", input_tokens: 900, output_tokens: 100, sessions: 4, api_calls: 12, estimated_cost: 0.5 },
    { model: "big", input_tokens: 3100, output_tokens: 600, sessions: 3, api_calls: 5, estimated_cost: 4.2 },
    { model: "free", input_tokens: 0, output_tokens: 0, sessions: 0, api_calls: 0, estimated_cost: 0 },
  ],
};
const cfg = (o: Partial<Parameters<typeof buildSeries>[1]>) => ({ metric: "tokens" as const, view: "days" as const, models: [], ...o });

describe("buildSeries", () => {
  it("gives tokens and sessions per day", () => {
    const t = buildSeries(usage, cfg({}));
    expect(t.rows.map((r) => r.value)).toEqual([1200, 3500]);
    expect(t.total).toBe(4700);
    expect(t.rows[1]).toMatchObject({ input: 3000, output: 500, label: "11-29" });
    expect(buildSeries(usage, cfg({ metric: "sessions" })).rows.map((r) => r.value)).toEqual([2, 5]);
  });
  it("shows cost and calls by model only, and says so", () => {
    const c = buildSeries(usage, cfg({ metric: "cost" }));
    expect(c.view).toBe("models");
    expect(c.coerced).toBe(true);
    expect(c.rows.map((r) => r.label)).toEqual(["big", "mini", "free"]);
    expect(buildSeries(usage, cfg({ metric: "calls", view: "models" })).coerced).toBe(false);
    expect(supportsDays("cost")).toBe(false);
  });
  it("filters models and sorts by value", () => {
    const s = buildSeries(usage, cfg({ view: "models", models: ["mini", "free"] }));
    expect(s.rows.map((r) => r.label)).toEqual(["mini", "free"]);
    expect(s.total).toBe(1000);
  });
  it("never has a zero maximum", () => {
    expect(buildSeries({ ...usage, daily: [] }, cfg({})).max).toBe(1);
  });
  it("lists model names sorted", () => {
    expect(modelNames(usage)).toEqual(["big", "free", "mini"]);
  });
});

describe("formatValue", () => {
  it("formats costs in dollars and counts compactly", () => {
    expect(formatValue("cost", 4.2)).toMatch(/^4,20/);
    expect(formatValue("cost", 0.004)).toBe("< 0,01 $");
    expect(formatValue("tokens", 1200)).toMatch(/1\s?200/);
    expect(formatValue("tokens", 3_800_000)).toMatch(/M/);
  });
});
