import { describe, expect, it } from "vitest";
import { approvalNote, doneNote, questionNote, tabTitle } from "./notify";

const base = { title: "Migrer la base", running: false, approval: false, question: false };

describe("tabTitle", () => {
  it("puts an action-needed state first", () => {
    expect(tabTitle({ ...base, approval: true })).toBe("● Approbation requise · Migrer la base");
    expect(tabTitle({ ...base, question: true })).toBe("● Question de l'assistant · Migrer la base");
  });
  it("marks a running turn and falls back to the product name", () => {
    expect(tabTitle({ ...base, running: true })).toBe("… Migrer la base · Neo");
    expect(tabTitle(base)).toBe("Migrer la base · Neo");
    expect(tabTitle({ ...base, title: "  " })).toBe("Neo");
    expect(tabTitle({ ...base, title: "", running: true })).toBe("… Neo");
  });
  it("approval wins over running", () => {
    expect(tabTitle({ ...base, running: true, approval: true })).toContain("Approbation");
  });
});

describe("notes", () => {
  it("builds an approval note with the command, clipped", () => {
    const n = approvalNote("x".repeat(300), "Projet");
    expect(n.title).toBe("Approbation requise");
    expect(n.body.length).toBeLessThanOrEqual(140);
    expect(n.body.startsWith("Projet : ")).toBe(true);
  });
  it("skips short turns and words failures differently", () => {
    expect(doneNote("c", 4, false)).toBeNull();
    expect(doneNote("c", 12, false)?.title).toBe("Tour terminé");
    expect(doneNote("c", 12, true)?.title).toMatch(/erreur/);
  });
  it("has a question note", () => {
    expect(questionNote("").body).toBe("Une question est posée.");
  });
});
