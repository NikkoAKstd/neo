import { expect, it } from "vitest";
import { fileOfLink, isSearchable, projectFiles } from "./documents";
import type { Project } from "./projects";

it("mène du lien cité au fichier de la conversation, à sa page", () => {
  expect(fileOfLink("documents/bail%20mars.pdf#page=12", "s1")).toEqual({ path: "/workspace/s1/documents/bail mars.pdf", page: 12 });
  expect(fileOfLink("./notes.md", "s1")).toEqual({ path: "/workspace/s1/notes.md" });
  expect(fileOfLink("@projets/r%C3%A9union.pdf#page=0", "s1")).toEqual({ path: "@projets/réunion.pdf" });
});

it("laisse les autres liens tranquilles et ne sort pas de l'espace", () => {
  for (const href of [undefined, "", "https://a.example/b.pdf", "javascript:alert(1)", "//a.example/x.pdf", "/settings/", "#page=2", "docs/", "../s2/x.pdf", "a/%2e%2e/%2e%2e/x.pdf", "%zz.pdf"])
    expect(fileOfLink(href, "s1"), href).toBeNull();
  expect(fileOfLink("notes.md", "")).toBeNull();
});

it("sait où sont les fichiers d'un projet", () => {
  const p = (o: object) => ({ id: "p_1", name: "x", folders: [], ...o }) as unknown as Project;
  expect(projectFiles(p({ workspace: "bail" }))).toBe("/project/p_1");
  expect(projectFiles(p({ path: "/srv/a", folders: [{ path: "/srv/a" }], folder_roots: { "/srv/a": "@projets/a" } }))).toBe("@projets/a");
  expect(projectFiles(p({ path: "/srv/a", folders: [{ path: "/srv/a" }], folder_roots: { "/srv/a": null } }))).toBeNull();
  expect(projectFiles(p({ isNoProject: true, workspace: "x" }))).toBeNull();
  expect(isSearchable("Devis.PDF") && !isSearchable("photo.png")).toBe(true);
});
