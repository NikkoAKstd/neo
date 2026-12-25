import { describe, expect, it } from "vitest";
import { describeSchedule, foreignZone, hasClockTime } from "./cron";

describe("describeSchedule", () => {
  it("traduit les cron courants", () => {
    expect(describeSchedule("30 8 * * *")).toBe("Chaque jour à 08:30");
    expect(describeSchedule("0 17 * * 1-5")).toBe("Du lundi au vendredi à 17:00");
    expect(describeSchedule("every 2h")).toBe("Toutes les 2 heures");
    expect(describeSchedule("every 60m")).toBe("Chaque heure");
    expect(describeSchedule("0 9 * * 1,3")).toBe("Chaque lundi, mercredi à 09:00");
    expect(describeSchedule("0 9 5 * *")).toBe("Le 5 de chaque mois à 09:00");
    expect(describeSchedule("once at 2027-01-04 09:00")).toContain("4 janvier 2027");
  });
  it("laisse intact ce qu'il ne comprend pas", () => {
    expect(describeSchedule("*/5 * * * *")).toBe("*/5 * * * *");
  });
});

describe("fuseau d'une tâche", () => {
  const winter = new Date("2026-12-22T12:00:00Z");
  it("se tait quand l'heure est la même qu'ici, le dit sinon", () => {
    expect(foreignZone("UTC", "Europe/Paris", winter)).toBe("UTC");
    expect(foreignZone("Europe/Madrid", "Europe/Paris", winter)).toBe("");
    expect(foreignZone("Europe/Paris", "Europe/Paris", winter)).toBe("");
    expect(foreignZone(undefined, "Europe/Paris", winter)).toBe("");
  });
  it("ne parle de fuseau que pour une heure du jour", () => {
    expect(hasClockTime("30 8 * * *")).toBe(true);
    expect(hasClockTime("every monday 9am")).toBe(true);
    expect(hasClockTime("every 30m")).toBe(false);
    expect(hasClockTime("in 2h")).toBe(false);
  });
});
