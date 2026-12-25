import { describe, expect, it } from "vitest";
import { MAX_TABS, closeTab, loadTabs, neighbour, openTab, saveTabs, tabState } from "./sessionTabs";

const mem = () => {
  const m = new Map<string, string>();
  return { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v) };
};

describe("sessionTabs", () => {
  it("ouvre, renomme sans doublon, ferme", () => {
    let t = openTab([], "a", "A");
    t = openTab(t, "b", "B");
    t = openTab(t, "a", "A2");
    expect(t).toEqual([{ id: "a", title: "A2" }, { id: "b", title: "B" }]);
    expect(closeTab(t, "a")).toEqual([{ id: "b", title: "B" }]);
  });
  it("borne le nombre d'onglets en chassant les plus anciens", () => {
    let t = openTab([], "0", "0");
    for (let i = 1; i < MAX_TABS + 3; i++) t = openTab(t, String(i), String(i));
    expect(t).toHaveLength(MAX_TABS);
    expect(t[0]!.id).toBe("3");
  });
  it("relit ce qu'il a écrit et ignore un contenu abîmé", () => {
    const kv = mem();
    saveTabs(kv, [{ id: "a", title: "A" }]);
    expect(loadTabs(kv)).toEqual([{ id: "a", title: "A" }]);
    kv.setItem("neo.session-tabs", "{pas du json");
    expect(loadTabs(kv)).toEqual([]);
    kv.setItem("neo.session-tabs", JSON.stringify([{ id: 1 }, { id: "x", title: "X" }]));
    expect(loadTabs(kv)).toEqual([{ id: "x", title: "X" }]);
  });
  it("l'état : réponse attendue avant tour en cours, non lu pour les autres", () => {
    expect(tabState({ running: true, asking: true }, false)).toBe("ask");
    expect(tabState({ running: true, asking: false }, true)).toBe("run");
    // Une demande dans une conversation qu'on ne regarde pas passe avant tout le reste.
    expect(tabState({ running: true, asking: true }, true)).toBe("ask");
    expect(tabState({ running: false, asking: false }, true)).toBe("unread");
    expect(tabState({ running: false, asking: false }, false)).toBe("");
  });
});

describe("neighbour", () => {
  const tabs = [
    { id: "a", title: "A" },
    { id: "b", title: "B" },
    { id: "c", title: "C" },
  ];
  it("prend l'onglet de droite, sinon celui de gauche", () => {
    expect(neighbour(tabs, "b")?.id).toBe("c");
    expect(neighbour(tabs, "c")?.id).toBe("b");
    expect(neighbour(tabs.slice(0, 1), "a")).toBeNull();
    expect(neighbour(tabs, "inconnu")).toBeNull();
  });
});
