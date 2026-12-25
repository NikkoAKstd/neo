import { describe, expect, it } from "vitest";
import { splitTitles } from "./kanban";

describe("splitTitles", () => {
  it("une tâche par ligne, sans puces ni doublons ni lignes vides", () => {
    expect(splitTitles("- Écrire le test\n  2) Corriger\n\n* Écrire le test\nPublier")).toEqual(["Écrire le test", "Corriger", "Publier"]);
  });
  it("borne à vingt titres de 200 caractères", () => {
    const many = Array.from({ length: 30 }, (_, i) => `t${i}`).join("\n");
    expect(splitTitles(many)).toHaveLength(20);
    expect(splitTitles("x".repeat(500))[0]).toHaveLength(200);
  });
});

import { parseQuick } from "./kanban";
describe("parseQuick", () => {
  it("lit la priorité et l'agent connu, laisse le reste", () => {
    expect(parseQuick("Corriger le test !! @coder", ["coder"])).toEqual({ title: "Corriger le test", priority: 2, assignee: "coder" });
    expect(parseQuick("Écrire à @inconnu", ["coder"])).toEqual({ title: "Écrire à @inconnu", priority: 0 });
    expect(parseQuick("!!! urgent", [])).toEqual({ title: "urgent", priority: 3 });
    expect(parseQuick("Quoi ! ça marche", [])).toEqual({ title: "Quoi ça marche", priority: 1 });
  });
});

import { dayKey, monthGrid, noonOf, parseDue, weekOf } from "./kanban";
describe("échéances", () => {
  // Mercredi 9 décembre 2026, 15 h.
  const now = new Date(2026, 11, 9, 15);
  it("lit les mots et les dates", () => {
    expect(dayKey(parseDue("aujourd'hui", now)!)).toBe("2026-12-09");
    expect(dayKey(parseDue("demain", now)!)).toBe("2026-12-10");
    expect(dayKey(parseDue("vendredi", now)!)).toBe("2026-12-11");
    expect(dayKey(parseDue("mercredi", now)!)).toBe("2026-12-16");
    expect(dayKey(parseDue("2027-01-03", now)!)).toBe("2027-01-03");
    expect(dayKey(parseDue("20/12", now)!)).toBe("2026-12-20");
    expect(dayKey(parseDue("1/3", now)!)).toBe("2027-03-01");
    expect(parseDue("31/02", now)).toBeNull();
    expect(parseDue("bientôt", now)).toBeNull();
  });
  it("garde l'échéance à midi pour rester sur son jour", () => {
    expect(new Date(noonOf(now) * 1000).getHours()).toBe(12);
  });
  it("la saisie rapide lit étiquettes et échéance", () => {
    expect(parseQuick("Relire la PR #web #Web ^vendredi !", [], now)).toEqual({ title: "Relire la PR", priority: 1, labels: ["web"], due: noonOf(new Date(2026, 11, 11)) });
    expect(parseQuick("Prix ^jamais", [], now)).toEqual({ title: "Prix ^jamais", priority: 0 });
  });
  it("semaine du lundi au dimanche, grille de six semaines", () => {
    expect(weekOf(now).map(dayKey)).toEqual(["2026-12-07", "2026-12-08", "2026-12-09", "2026-12-10", "2026-12-11", "2026-12-12", "2026-12-13"]);
    const g = monthGrid(now);
    expect(g).toHaveLength(42);
    expect(dayKey(g[0]!)).toBe("2026-11-30");
  });
});

describe("boardSlug", () => {
  it("garde les lettres des noms accentués", async () => {
    const { boardSlug } = await import("./kanban");
    expect(boardSlug("Équipe été 2026")).toBe("equipe-ete-2026");
    expect(boardSlug("***")).toBe("tableau");
  });
});
