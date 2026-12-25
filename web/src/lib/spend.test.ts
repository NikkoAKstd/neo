import { describe, expect, it } from "vitest";
import { budgetShare, formatUsd, spendLines, type Cost } from "./spend";

const row = (usd: number) => ({ usd, input_tokens: 0, output_tokens: 0 });
const c: Cost = {
  period_days: 7,
  total_usd: 3,
  daily: [{ day: "2026-12-09", ...row(1) }, { day: "2026-12-10", ...row(2) }],
  by_model: [{ model: "b", ...row(1) }, { model: "a", ...row(1) }, { model: "z", ...row(5) }],
  by_profile: [{ profile: "default", ...row(3) }],
  unpriced: [],
  today: { usd: 2, budget_usd: 4 },
};

describe("spend", () => {
  it("garde l'ordre du temps par jour, et les plus coûteux d'abord par modèle", () => {
    expect(spendLines(c, "days").map((l) => l.label)).toEqual(["12-09", "12-10"]);
    expect(spendLines(c, "models").map((l) => l.key)).toEqual(["z", "a", "b"]);
    expect(spendLines(c, "profiles")).toEqual([{ key: "default", label: "default", usd: 3 }]);
  });
  it("mesure la part du plafond du jour, plafonnée à 1, et rien sans plafond", () => {
    expect(budgetShare(c.today)).toBe(0.5);
    expect(budgetShare({ usd: 9, budget_usd: 4 })).toBe(1);
    expect(budgetShare({ usd: 9, budget_usd: null })).toBeNull();
    expect(budgetShare({ usd: 0, budget_usd: 0 })).toBeNull();
  });
  it("formate les dollars", () => {
    expect(formatUsd(0)).toContain("0,00");
    expect(formatUsd(-0)).toBe(formatUsd(0));
    expect(formatUsd(0.004)).toBe("< 0,01 $");
    expect(formatUsd(12.5)).toContain("12,50");
  });
});
