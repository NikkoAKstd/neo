import { describe, expect, it } from "vitest";
import { draftCalls, mergeDraft } from "./draft";

describe("draftCalls", () => {
  it("n'envoie rien quand rien n'est choisi", () => {
    expect(draftCalls({})).toEqual([]);
    expect(draftCalls({ profile: "bot" })).toEqual([]);
  });

  it("met le modèle en premier et ne rend que les réglages choisis", () => {
    expect(draftCalls({ planReview: true, approval: "smart", effort: "high", model: "m1", fast: false })).toEqual([
      { key: "model", value: "m1" },
      { key: "reasoning_effort", value: "high" },
      { key: "approval_mode", value: "smart" },
      { key: "fast", value: "normal" },
      { key: "plan_review", value: "1" },
    ]);
  });

  it("envoie le mode plan (on/off) après la session", () => {
    expect(draftCalls({ planMode: true })).toEqual([{ key: "plan_mode", value: "on" }]);
    expect(draftCalls({ planMode: false })).toEqual([{ key: "plan_mode", value: "off" }]);
  });

  it("garde un « faux » explicite (plan_review à 0)", () => {
    expect(draftCalls({ planReview: false })).toEqual([{ key: "plan_review", value: "0" }]);
  });
});

describe("mergeDraft", () => {
  it("cumule les choix", () => {
    expect(mergeDraft({ model: "m1" }, { approval: "off" })).toEqual({ model: "m1", approval: "off" });
  });

  it("changer de profil efface modèle, effort et vitesse mais garde le mode", () => {
    const d = { profile: "a", model: "m1", effort: "high", fast: true, approval: "smart", planReview: true };
    expect(mergeDraft(d, { profile: "b" })).toEqual({ profile: "b", approval: "smart", planReview: true });
  });

  it("garde ce qui arrive avec le nouveau profil dans le même appel", () => {
    expect(mergeDraft({ model: "m1" }, { profile: "b", model: "m2" })).toEqual({ profile: "b", model: "m2" });
  });

  it("changer de profil efface aussi le projet, « aucun projet » le retire", () => {
    const project = { id: "p1", name: "Site", cwd: "/srv/site" };
    expect(mergeDraft({ profile: "a", project, workspace: "equipe" }, { profile: "b" })).toEqual({ profile: "b" });
    expect(mergeDraft({ profile: "a", project }, { project: undefined })).toEqual({ profile: "a" });
  });

  it("reprendre le même profil ne perd rien", () => {
    const d = { profile: "a", model: "m1" };
    expect(mergeDraft(d, { profile: "a" })).toEqual(d);
  });
});

describe("mergeDraft : projet géré", () => {
  it("changer de projet retire l'espace venu du projet précédent, pas un espace choisi à part", () => {
    const managed = mergeDraft({}, { project: { id: "p1", name: "A", cwd: "" }, workspace: "equipe", projectWorkspace: "equipe" });
    expect(managed.workspace).toBe("equipe");
    const other = mergeDraft(managed, { project: { id: "p2", name: "B", cwd: "/srv/b" } });
    expect(other.workspace).toBeUndefined();
    expect(other.projectWorkspace).toBeUndefined();
    const none = mergeDraft(managed, { project: undefined });
    expect(none.workspace).toBeUndefined();
    const own = mergeDraft({ workspace: "labo" }, { project: { id: "p2", name: "B", cwd: "/srv/b" } });
    expect(own.workspace).toBe("labo");
    const swap = mergeDraft(managed, { project: { id: "p3", name: "C", cwd: "" }, workspace: "autre", projectWorkspace: "autre" });
    expect(swap.workspace).toBe("autre");
  });
});
