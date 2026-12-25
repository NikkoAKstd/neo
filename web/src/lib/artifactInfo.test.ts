import { describe, expect, it } from "vitest";
import { sizeLabel, type Artifact, type ArtifactVersion, type VersionInfo } from "./artifacts";
import { artifactInfo } from "./artifactInfo";

const art: Artifact = { id: "art_1", profile: "default", owner: null, session_id: null, title: "Rapport", kind: "markdown", language: "", version: 2, size: 3000, created_at: 1000, updated_at: 2000, folder_id: "f1", project_id: null, editable_by: "owner" };
const ver: ArtifactVersion = { version: 2, content: "é".repeat(1500), note: "relu", author: "user", created_at: 2000 };
const versions: VersionInfo[] = [
  { version: 2, note: "relu", author: "user", size: 3000, created_at: 2000 },
  { version: 1, note: "", author: "agent", size: 1000, created_at: 1000 },
];
const places = { folders: [{ id: "f1", name: "Clients" }], projects: [] };
const rows = (a: Artifact, mediaSize: number | null = null) => Object.fromEntries(artifactInfo(a, ver, versions, mediaSize, places));

describe("sizeLabel", () => {
  it("goes up to gigabytes", () => {
    expect(sizeLabel(3 * 1024 ** 3)).toBe("3,0 Go");
    expect(sizeLabel(5 * 1024 ** 2)).toBe("5,0 Mo");
  });
});

describe("artifactInfo", () => {
  it("gives the size in bytes of the shown version and the weight of the whole history", () => {
    const r = rows(art);
    expect(r["Taille"]).toBe("2,9 Ko");
    expect(r["Versions"]).toBe("2 · 3,9 Ko au total");
    expect(r["Dossier"]).toBe("Clients");
    expect(r["Note"]).toBe("relu");
    expect(r["Projet"]).toBeUndefined();
  });
  it("gives the size of the file for a media, not of its path", () => {
    const video: Artifact = { ...art, kind: "video" };
    expect(rows(video, 7 * 1024 ** 2)["Taille"]).toBe("7,0 Mo");
    expect(rows(video)["Taille"]).toBe("…");
    expect(rows(video)["Fichier"]).toBe(ver.content);
    expect(rows(video)["Versions"]).toBe("2");
  });
});
