import { describe, expect, it } from "vitest";
import { applyMention, candidates, mentionAt, mentionText, type Mention } from "./mention";

const agents: Mention[] = [{ kind: "agent", id: "coder", label: "Codeur" }, { kind: "agent", id: "veille", label: "Veille" }];
const sessions: Mention[] = [{ kind: "session", id: "s1", label: "Feuille de route CLI" }];

describe("mention", () => {
  it("repère un @mot sous le curseur, pas dans une adresse e-mail", () => {
    expect(mentionAt("salut @co", 9)).toEqual({ start: 6, query: "co" });
    expect(mentionAt("@", 1)).toEqual({ start: 0, query: "" });
    expect(mentionAt("nico@mail", 9)).toBeNull();
    expect(mentionAt("salut @co fini", 14)).toBeNull();
  });
  it("filtre sans accents ni casse, agents avant conversations", () => {
    expect(candidates("", agents, sessions)).toHaveLength(3);
    expect(candidates("COD", agents, sessions).map((m) => m.id)).toEqual(["coder"]);
    expect(candidates("feuille", agents, sessions).map((m) => m.id)).toEqual(["s1"]);
    expect(candidates("zzz", agents, sessions)).toEqual([]);
  });
  it("insère une mention et replace le curseur", () => {
    const r = applyMention("salut @co ok", 6, 9, agents[0]!);
    expect(r.text).toBe("salut @coder  ok");
    expect(r.caret).toBe(13);
    expect(mentionText(sessions[0]!)).toBe("«\u00a0Feuille de route CLI\u00a0» (conversation s1)");
  });
});
