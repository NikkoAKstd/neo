import { describe, expect, it } from "vitest";
import { byScore, chatChoices, routingChoices } from "./modelChoices";
import type { ProviderOpt } from "./settings";

const d = (alias: string, id: string, extra: object = {}) => ({ alias, id, context_window: 1, supports_vision: false, supports_tools: true, supports_reasoning: false, fast: false, ...extra });

describe("chatChoices", () => {
  it("ne garde que les modèles de texte et l'alias Auto, sans doublon", () => {
    const p: ProviderOpt = {
      slug: "default", name: "openrouter", is_current: true, authenticated: true,
      models: ["a/chat", "a/chat", "b/tts", "c/wan"],
      model_details: [
        d("chat", "a/chat", { output: "chat" }),
        d("auto", "a/chat", { auto_router: "a/router" }),
        d("tts", "b/tts", { output: "speech" }),
        d("wan", "c/wan", { output: "video" }),
        d("dup", "a/chat", { output: "chat" }),
      ],
    };
    expect(chatChoices(p)).toEqual([{ value: "auto", label: "Auto", auto: true }, { value: "a/chat", label: "a/chat" }]);
  });
  it("sans détails, liste les modèles tels quels", () => {
    const p = { slug: "x", name: "x", is_current: false, authenticated: true, models: ["m1"] } as ProviderOpt;
    expect(chatChoices(p)).toEqual([{ value: "m1", label: "m1" }]);
  });
  it("trie du plus au moins capable, Auto en tête, les non classés en dernier", () => {
    const p: ProviderOpt = {
      slug: "x", name: "x", is_current: true, authenticated: true, models: [],
      model_details: [
        d("low", "m/low", { score: 20 }),
        d("none", "m/none"),
        d("auto", "m/low", { auto_router: "m/router" }),
        d("top", "m/top", { score: 70 }),
      ],
    };
    expect(chatChoices(p).map((c) => c.value)).toEqual(["auto", "m/top", "m/low", "m/none"]);
  });
});

describe("byScore", () => {
  it("garde l'ordre d'origine à score égal", () => {
    expect(byScore(["a", "b", "c"], () => 5)).toEqual(["a", "b", "c"]);
  });
});

describe("routingChoices", () => {
  const providers: ProviderOpt[] = [{
    slug: "openrouter", name: "openrouter", is_current: true, authenticated: true,
    models: ["typesafe/jev-1.16", "m/fast", "m/tts", "typesafe/jev-1.16"],
    model_details: [
      d("jev-1-16", "typesafe/jev-1.16", { output: "decisions", label: "typesafe/jev-1.16" }),
      d("fast", "m/fast"),
      d("tts", "m/tts", { output: "speech" }),
      d("auto", "typesafe/jev-1.16", { auto_router: "typesafe/jev-1.16" }),
    ],
  }];
  it("donne l'alias déclaré, seul nom que la configuration accepte, jamais l'identifiant du modèle", () => {
    expect(routingChoices(providers, "router")).toEqual([
      { value: "fast", label: "fast" },
      { value: "tts", label: "tts" },
      { value: "jev-1-16", label: "typesafe/jev-1.16" },
    ]);
  });
  it("ne propose pour un palier que les modèles de texte", () => {
    expect(routingChoices(providers, "tier")).toEqual([{ value: "fast", label: "fast" }]);
  });
});
