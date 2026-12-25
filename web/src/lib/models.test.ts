import { describe, expect, it } from "vitest";
import { sessionCost, contextShare, effortRank, effortSteps, nearestEffort, filterCatalog, formatCost, formatPrice, formatTokens, NO_FILTER, turnCost, usageCounts, providerName } from "./models";
import type { CatalogModel } from "./settings";

const m = (o: Partial<CatalogModel> & { id: string }): CatalogModel => ({ usage: "chat", context_source: "catalog", input_modalities: [], output_modalities: [], declared: false, ...o });

describe("effort", () => {
  it("ranks levels from none to max, ultra being an old name of max", () => {
    expect(["none", undefined, "minimal", "max", "ultra"].map(effortRank)).toEqual([0, 0, 1, 6, 6]);
  });
  it("offers the levels of the model only, in order", () => {
    expect(effortSteps(["max", "high", "low", "none"])).toEqual(["none", "low", "high", "max"]);
    expect(effortSteps([])).toEqual([]);
    expect(effortSteps(null)).toEqual(["low", "medium", "high"]);
  });
  it("goes to the nearest level, the lower of two", () => {
    expect(nearestEffort("medium", ["low", "high"])).toBe("low");
    expect(nearestEffort("ultra", ["low", "high", "xhigh"])).toBe("xhigh");
    expect(nearestEffort("none", ["low", "high"])).toBe("low");
    expect(nearestEffort("medium", ["none", "high", "xhigh"])).toBe("high");
    expect(nearestEffort("", ["low"])).toBeNull();
  });
});

describe("prices", () => {
  it("formats in french", () => {
    expect(formatPrice(0)).toBe("gratuit");
    expect(formatPrice(null)).toBe("—");
    expect(formatPrice(0.15)).toMatch(/^0,15/);
    expect(formatPrice(15)).toMatch(/^15\s\$$/);
  });
  it("costs a typical turn", () => {
    expect(turnCost(1, 5)).toBeCloseTo(0.03);
    expect(turnCost(null, 5)).toBeNull();
    expect(formatCost(0.03)).toMatch(/^0,03/);
    expect(formatCost(0.0000001)).toBe("< 0,001 $");
    expect(formatCost(null)).toBe("—");
  });
  it("formats token counts and the context gauge", () => {
    expect(formatTokens(128_000)).toBe("128 k");
    expect(formatTokens(1_000_000)).toBe("1 M");
    expect(formatTokens(null)).toBe("—");
    expect(contextShare(0)).toBe(0);
    expect(contextShare(8_000)).toBeLessThan(contextShare(200_000));
    expect(contextShare(10_000_000)).toBe(1);
  });
});

describe("catalog filter", () => {
  const list = [
    m({ id: "a/cheap", price_input: 0.1, price_output: 0.2, context_window: 8000 }),
    m({ id: "b/vision", supports_vision: true, usage: "multimodal", price_input: 3, price_output: 15, context_window: 200000 }),
    m({ id: "c/embed", usage: "embedding", declared: true }),
  ];
  it("searches every term in the id or name", () => {
    expect(filterCatalog(list, { ...NO_FILTER, q: "b vis" }).map((x) => x.id)).toEqual(["b/vision"]);
  });
  it("filters by usage, capability and declared", () => {
    expect(filterCatalog(list, { ...NO_FILTER, usage: "embedding" })).toHaveLength(1);
    expect(filterCatalog(list, { ...NO_FILTER, vision: true }).map((x) => x.id)).toEqual(["b/vision"]);
    expect(filterCatalog(list, { ...NO_FILTER, hideDeclared: true })).toHaveLength(2);
  });
  it("sorts by price with unknown last, or by context", () => {
    expect(filterCatalog(list, { ...NO_FILTER, sort: "price" }).map((x) => x.id)).toEqual(["a/cheap", "b/vision", "c/embed"]);
    expect(filterCatalog(list, { ...NO_FILTER, sort: "context" })[0]?.id).toBe("b/vision");
  });
  it("counts usages", () => {
    expect(usageCounts(list)).toEqual([["chat", 1], ["multimodal", 1], ["embedding", 1]]);
  });
});

describe("sessionCost", () => {
  it("prices input and output tokens per million", () => {
    expect(sessionCost(1_000_000, 100_000, undefined, { price_input: 3, price_output: 15 })).toBeCloseTo(4.5);
    expect(sessionCost(0, 0, 0, { price_input: 3, price_output: 15 })).toBe(0);
  });
  it("prices what the provider read from its cache, at full price when unknown", () => {
    expect(sessionCost(1_000_000, 0, 900_000, { price_input: 4, price_output: 20, price_cache_read: 0.2 })).toBeCloseTo(0.58);
    expect(sessionCost(1_000_000, 0, 900_000, { price_input: 4, price_output: 20, price_cache_read: null })).toBeCloseTo(4);
  });
  it("is unknown without tokens or prices", () => {
    expect(sessionCost(undefined, 5, 0, { price_input: 1, price_output: 1 })).toBeNull();
    expect(sessionCost(5, 5, 0, { price_input: null, price_output: 1 })).toBeNull();
    expect(sessionCost(5, 5, 0, { price_input: 1 })).toBeNull();
    expect(sessionCost(5, 5, 0, null)).toBeNull();
  });
});

describe("providerName", () => {
  const all = [
    { slug: "default", name: "openrouter", is_default: true },
    { slug: "openrouter", name: "openrouter" },
  ];
  it("marks the implicit provider only when its name clashes", () => {
    expect(all.map((p) => providerName(p, all))).toEqual(["openrouter · par défaut", "openrouter"]);
    expect(providerName(all[0]!, [all[0]!])).toBe("openrouter");
  });
});
