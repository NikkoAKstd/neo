import { describe, expect, it } from "vitest";
import { addDelta, comparable, firstPicks, lastPicks, mergeCompare, nextPick, readCompare, rememberPicks, type Compare } from "./compare";
import type { ProviderOpt } from "./settings";

const answer = (extra: object = {}) => ({ model: "a", text: "", status: "running" as const, error: null, seconds: 0, input_tokens: 0, output_tokens: 0, cost_usd: null, ...extra });
const cmp = (...answers: ReturnType<typeof answer>[]): Compare => ({ compare_id: "c1", question: "?", answers });
const d = (index: number, at: number, text: string, id = "c1") => ({ compare_id: id, index, at, text });

describe("les réponses qui arrivent", () => {
  it("ajoute chaque morceau à sa réponse, une seule fois", () => {
    let c: Compare | null = cmp(answer(), answer({ model: "b" }));
    c = addDelta(c, d(0, 0, "Port "));
    c = addDelta(c, d(1, 0, "80"));
    c = addDelta(c, d(0, 5, "😀"));
    c = addDelta(c, d(0, 7, "8080"));
    expect(c!.answers.map((a) => a.text)).toEqual(["Port 😀8080", "80"]);
    // Déjà compris dans l'état lu, après un trou, ou d'une autre comparaison.
    for (const late of [d(0, 0, "Port "), d(0, 40, "x"), d(0, 11, "x", "c0"), d(7, 0, "x")]) expect(addDelta(c, late)).toBe(c);
  });
  it("n'ajoute rien à une réponse finie, ni sans comparaison", () => {
    const c = cmp(answer({ status: "done" }));
    expect(addDelta(c, d(0, 0, "x"))).toBe(c);
    expect(addDelta(null, d(0, 0, "x"))).toBeNull();
  });
  it("un état en retard ne raccourcit rien ; une réponse finie remplace toujours", () => {
    const now = cmp(answer({ text: "Port 8080" }), answer({ text: "80", status: "done" }));
    const late = cmp(answer({ text: "Port" }), answer({ text: "8" }));
    expect(mergeCompare(now, late).answers).toEqual(now.answers);
    const end = cmp(answer({ text: "8080", status: "done" }), answer({ text: "80", status: "done" }));
    expect(mergeCompare(now, end)).toEqual(end);
    expect(mergeCompare(now, { ...late, compare_id: "c2" }).answers[0]!.text).toBe("Port");
  });
  it("refuse ce qui n'est pas une comparaison", () => {
    expect(readCompare(null)).toBeNull();
    expect(readCompare({ compare_id: "c" })).toBeNull();
  });
});

describe("les modèles à comparer", () => {
  const m = (alias: string, id: string, extra: object = {}) => ({ alias, id, context_window: 1, supports_vision: false, supports_tools: true, supports_reasoning: false, fast: false, ...extra });
  const providers = [
    {
      slug: "x", name: "x", is_current: true, authenticated: true, models: [],
      model_details: [
        m("low", "m/low", { score: 20 }), m("top", "m/top", { score: 70 }), m("mid", "m/mid", { score: 50 }),
        m("auto", "m/low", { auto_router: "m/router" }), m("img", "m/img", { output: "image" }),
        m("cc", "m/harness", { score: 90, matrix: [{ id: "background", supported: false }] }),
      ],
    },
  ] as ProviderOpt[];
  const models = comparable(providers);
  it("ni Auto, ni image, ni harnais externe ; du plus au moins capable", () => {
    expect(models.map((x) => x.value)).toEqual(["m/top", "m/mid", "m/low"]);
  });
  it("part du modèle courant et du meilleur autre", () => {
    expect(firstPicks(models, "m/low", [])).toEqual(["m/low", "m/top"]);
    expect(firstPicks(models, "auto", [])).toEqual(["m/top", "m/mid"]);
  });
  it("reprend la dernière comparaison si ses modèles existent encore", () => {
    const kept: Record<string, string> = {};
    rememberPicks({ setItem: (k, v) => void (kept[k] = v) }, ["m/mid", "m/low"]);
    const last = lastPicks({ getItem: (k) => kept[k] ?? null });
    expect(firstPicks(models, "m/top", last)).toEqual(["m/mid", "m/low"]);
    expect(firstPicks(models, "m/top", ["gone", "m/low"])).toEqual(["m/top", "m/mid"]);
    expect(lastPicks({ getItem: () => "{" })).toEqual([]);
  });
  it("propose un troisième modèle tant qu'il en reste", () => {
    expect(nextPick(models, ["m/top", "m/low"])).toBe("m/mid");
    expect(nextPick(models, ["m/top", "m/low", "m/mid"])).toBeUndefined();
  });
});
