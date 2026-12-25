import { describe, expect, it, vi } from "vitest";
import { accessRows, roomSeats, WORKSPACE_NAME, type SharedWorkspace } from "./workspaces";

describe("workspaces", () => {
  it("accepte les noms du serveur et refuse les autres", () => {
    for (const ok of ["proj", "a", "mon-projet_2", "0x"]) expect(WORKSPACE_NAME.test(ok)).toBe(true);
    for (const bad of ["", "A", "a b", "../x", "-a", "a".repeat(33)]) expect(WORKSPACE_NAME.test(bad)).toBe(false);
  });
  it("assoit l'owner puis les membres", () => {
    const w: SharedWorkspace = { name: "p", owner: "coder", role: "owner", members: [{ profile: "writer", mode: "ro" }] };
    expect(roomSeats(w)).toEqual(["coder", "writer"]);
  });
});

describe("accessRows", () => {
  const w: SharedWorkspace = { name: "equipe", owner: "default", role: "owner", members: [{ profile: "veille", mode: "ro" }] };
  it("montre le propriétaire puis les invités : l'accès est toujours une invitation", () => {
    expect(accessRows(w)).toEqual([
      { profile: "default", origin: "owner" },
      { profile: "veille", origin: "invited", mode: "ro" },
    ]);
  });
});

describe("applyFileAccess", () => {
  const w: SharedWorkspace = { name: "equipe", owner: "default", role: "owner", members: [{ profile: "veille", mode: "ro" }] };
  it("invite, change le droit ou exclut selon l'écart, et ne touche pas à ce qui est déjà bon", async () => {
    const calls: Array<[string, string, string, string?]> = [];
    vi.doMock("./rpc", () => ({ rpc: async (m: string, p: { name: string; member: string; mode?: string }) => void calls.push([m, p.name, p.member, p.mode]) }));
    vi.resetModules();
    const { applyFileAccess } = await import("./workspaces");
    await applyFileAccess("default", w, { veille: "ro", coder: "rw", ops: "" });
    expect(calls).toEqual([["workspaces.shared.invite", "equipe", "coder", "rw"]]);
    calls.length = 0;
    await applyFileAccess("default", w, { veille: "", coder: "ro" });
    expect(calls).toEqual([
      ["workspaces.shared.kick", "equipe", "veille", undefined],
      ["workspaces.shared.invite", "equipe", "coder", "ro"],
    ]);
  });
});
