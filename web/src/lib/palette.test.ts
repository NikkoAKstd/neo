import { describe, expect, it } from "vitest";
import { byGroup, rank, score } from "./palette";

describe("score", () => {
  it("prefers exact, then prefix, then word start, then substring, then subsequence", () => {
    expect(score("chat", "Chat")).toBeGreaterThan(score("chat", "Chatter"));
    expect(score("not", "Notes")).toBeGreaterThan(score("not", "Annotations"));
    expect(score("conv", "Nouvelle conversation")).toBeGreaterThan(score("onv", "Nouvelle conversation"));
    expect(score("nvc", "Nouvelle conversation")).toBeGreaterThan(0);
    expect(score("zzz", "Nouvelle conversation")).toBe(0);
  });
  it("ignores accents and case", () => {
    expect(score("tache", "Tâches")).toBeGreaterThan(0);
    expect(score("MEMOIRE", "Mémoire")).toBeGreaterThan(0);
  });
  it("an empty query matches everything", () => {
    expect(score("", "x")).toBe(1);
  });
});

describe("rank", () => {
  const items = [
    { id: "a", label: "Aller à Réglages", group: "Aller à" },
    { id: "b", label: "Nouvelle conversation", group: "Actions" },
    { id: "c", label: "Reprendre : budget", group: "Conversations", hint: "hier" },
  ];
  it("keeps order without a query", () => {
    expect(rank(items, " ").map((e) => e.id)).toEqual(["a", "b", "c"]);
  });
  it("filters and orders by quality", () => {
    expect(rank(items, "regl").map((e) => e.id)).toEqual(["a"]);
    expect(rank(items, "nouv")[0]?.id).toBe("b");
    expect(rank(items, "hier").map((e) => e.id)).toEqual(["c"]);
    expect(rank(items, "qqq")).toEqual([]);
  });
});

describe("byGroup", () => {
  it("keeps each group together, best group first, order kept inside", () => {
    const e = (id: string, group: string) => ({ id, label: id, group });
    const out = byGroup([e("a", "Actions"), e("b", "Artefacts"), e("c", "Actions"), e("d", "Artefacts")]);
    expect(out.map((x) => x.id)).toEqual(["a", "c", "b", "d"]);
  });
});
