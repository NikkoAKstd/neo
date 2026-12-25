import { describe, expect, it } from "vitest";
import { emptySchedule, readSchedule, writeSchedule } from "./scheduleBuilder";

describe("planification en champs", () => {
  it("relit ce que le serveur affiche et le réécrit à l'identique", () => {
    for (const [display, repeat, back] of [
      ["every 30m", "minutes", "every 30m"],
      ["every 120m", "hours", "every 2h"],
      ["30 8 * * *", "daily", "30 8 * * *"],
      ["0 17 * * 1-5", "weekly", "0 17 * * 1-5"],
      ["0 9 * * 0,6", "weekly", "0 9 * * 0,6"],
      ["5 7 1 * *", "monthly", "5 7 1 * *"],
      ["once at 2027-01-04 09:00", "once", "2027-01-04T09:00"],
      ["webhook", "webhook", "webhook"],
      ["*/5 * * * *", "advanced", "*/5 * * * *"],
      ["0 9 * 3 *", "advanced", "0 9 * 3 *"],
      ["every monday 9am", "advanced", "every monday 9am"],
    ] as const) {
      const d = readSchedule(display);
      expect([display, d.repeat]).toEqual([display, repeat]);
      expect(writeSchedule(d)).toBe(back);
    }
  });
  it("compte le dimanche 7 comme 0 et la semaine entière comme chaque jour", () => {
    expect(readSchedule("0 9 * * 7").days).toEqual([0]);
    expect(writeSchedule({ ...emptySchedule(), repeat: "weekly", days: [0, 1, 2, 3, 4, 5, 6] })).toBe("0 9 * * *");
  });
  it("n'écrit rien d'incomplet", () => {
    const e = emptySchedule();
    expect(writeSchedule({ ...e, repeat: "weekly", days: [] })).toBe("");
    expect(writeSchedule({ ...e, time: "" })).toBe("");
    expect(writeSchedule({ ...e, repeat: "once" })).toBe("");
    expect(writeSchedule({ ...e, repeat: "minutes", n: 0 })).toBe("");
    expect(writeSchedule({ ...e, repeat: "monthly", monthDay: 32 })).toBe("");
  });
});
