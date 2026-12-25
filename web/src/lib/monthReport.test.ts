import { expect, it } from "vitest";
import { monthName, shift, thisMonth, versus } from "./monthReport";

it("passe d'un mois à l'autre, même au changement d'année", () => {
  expect(shift("2026-01", -1)).toBe("2025-12");
  expect(shift("2026-12", 1)).toBe("2027-01");
  expect(monthName("2026-11")).toBe("novembre 2026");
  expect(thisMonth(new Date("2026-12-31T23:30:00Z"))).toBe("2026-12");
});
it("compare au mois d'avant, ou se tait", () => {
  const r = { partial: false, total_usd: 11.2, previous_usd: 10 };
  expect(versus(r)).toBe("+12 % par rapport au mois d'avant");
  expect(versus({ ...r, partial: true, total_usd: 5 })).toBe("−50 % par rapport aux mêmes jours du mois d'avant");
  expect(versus({ ...r, previous_usd: 0 })).toBe("");
});
