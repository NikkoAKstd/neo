import { describe, expect, it } from "vitest";
import { Conversation } from "./conversation";
import type { Gateway } from "./gateway";

/** Faux socket : enregistre les appels RPC et répond comme le serveur. */
function fake() {
  const calls: Array<{ method: string; params: Record<string, unknown> }> = [];
  const gw = {
    connection: "open",
    call: async (method: string, params: Record<string, unknown>) => {
      calls.push({ method, params });
      if (method === "session.create") return { session_id: "live1", stored_session_id: "st1", info: { model: "base", profile_name: String(params.profile ?? "default") } };
      if (method === "session.workspace.use") return { workspace: params.name };
      if (method === "config.set") return { value: params.value, supported: true };
      return {};
    },
  } as unknown as Gateway;
  return { calls, conv: new Conversation(gw) };
}

describe("réglages avant le premier message", () => {
  it("ouvre la session avec le profil choisi puis applique les réglages, modèle d'abord", async () => {
    const { conv, calls } = fake();
    conv.setDraft({ profile: "bot", approval: "off", effort: "high", model: "m1" });
    await conv.ensure();
    expect(calls.map((c) => [c.method, c.params.key ?? c.params.profile])).toEqual([
      ["session.create", "bot"],
      ["config.set", "model"],
      ["config.set", "reasoning_effort"],
      ["config.set", "approval_mode"],
    ]);
    expect(calls.slice(1).every((c) => c.params.session_id === "live1")).toBe(true);
    expect(conv.getState().draft).toEqual({});
    expect(conv.getState().model).toBe("m1");
  });

  it("n'ouvre qu'une session pour deux appels simultanés", async () => {
    const { conv, calls } = fake();
    await Promise.all([conv.ensure(), conv.ensure()]);
    expect(calls.filter((c) => c.method === "session.create")).toHaveLength(1);
  });

  it("ignore le brouillon une fois la session ouverte", async () => {
    const { conv } = fake();
    await conv.ensure();
    conv.setDraft({ model: "autre" });
    expect(conv.getState().draft).toEqual({});
  });

  it("startDraft revient à l'écran vide, sans session, et ouvre dans le dossier du projet au premier envoi", async () => {
    const { conv, calls } = fake();
    await conv.ensure();
    calls.length = 0;
    conv.startDraft({ profile: "bot", project: { id: "p1", name: "Site", cwd: "/srv/site" } });
    expect(conv.getState().liveId).toBeNull();
    expect(conv.getState().storedId).toBeNull();
    expect(calls).toHaveLength(0);
    await conv.ensure();
    expect(calls[0]).toMatchObject({ method: "session.create", params: { profile: "bot", cwd: "/srv/site" } });
  });

  it("utilise le workspace partagé choisi dès l'ouverture, avant les réglages", async () => {
    const { conv, calls } = fake();
    conv.startDraft({ profile: "bot", workspace: "equipe", approval: "smart" });
    await conv.ensure();
    expect(calls.map((c) => c.method)).toEqual(["session.create", "session.workspace.use", "config.set"]);
    expect(calls[1]!.params).toMatchObject({ session_id: "live1", name: "equipe" });
    expect(conv.getState()).toMatchObject({ workspaceName: "equipe", workspaceKind: "shared" });
  });
});
