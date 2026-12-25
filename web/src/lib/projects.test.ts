import { describe, expect, it } from "vitest";
import { isManaged, PROJECT_COLORS, projectColor, projectDraft, workspaceSlug } from "./projects";
import { WORKSPACE_NAME } from "./workspaces";

describe("projectColor", () => {
  it("n'accepte que #rrggbb", () => {
    expect(projectColor({ color: "#3e63dd" })).toBe("#3e63dd");
    expect(projectColor({ color: "red; background:url(x)" })).toBeUndefined();
    expect(projectColor({ color: null })).toBeUndefined();
  });
  it("toutes les couleurs proposées sont valides", () => {
    for (const c of PROJECT_COLORS) expect(projectColor({ color: c })).toBe(c);
  });
});

describe("projets gérés", () => {
  const base = { id: "p1", name: "Équipe", label: "Équipe", path: null, isNoProject: false, folders: [], session_count: 0, preview_sessions: [] };
  it("un projet sans dossier relié à un espace est géré ; avec dossier, ou sans espace, non", () => {
    expect(isManaged({ ...base, workspace: "equipe" })).toBe(true);
    expect(isManaged({ ...base })).toBe(false);
    expect(isManaged({ ...base, workspace: "equipe", folders: [{ path: "/srv/x" }] })).toBe(false);
    expect(isManaged({ ...base, workspace: "equipe", isNoProject: true })).toBe(false);
  });
  it("le brouillon d'un projet géré porte son espace, celui d'un projet d'hôte son dossier", () => {
    expect(projectDraft({ ...base, workspace: "equipe" })).toEqual({ project: { id: "p1", name: "Équipe", cwd: "" }, workspace: "equipe", projectWorkspace: "equipe" });
    expect(projectDraft({ ...base, folders: [{ path: "/srv/x" }], primary_path: "/srv/x" })).toEqual({ project: { id: "p1", name: "Équipe", cwd: "/srv/x" } });
  });
  it("propose un nom d'espace valide pour le serveur", () => {
    expect(workspaceSlug("Équipe Été 2026 !")).toBe("equipe-ete-2026");
    expect(workspaceSlug("   ")).toBe("");
    expect(workspaceSlug("a".repeat(40)).length).toBe(32);
    for (const n of ["Mon super projet", "Équipe", "x", "Ça va ?"]) expect(WORKSPACE_NAME.test(workspaceSlug(n))).toBe(true);
  });
});
