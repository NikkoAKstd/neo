import { describe, expect, it } from "vitest";
import { DEFAULT_LAYOUT, SPECS, addWidget, addable, defaultConfig, freshDefault, aloneOnRow, moveBefore, moveWidget, parseLayout, removeWidget, resizeWidget, sanitizeConfig, serialize, setConfig, type Layout } from "./widgets";

const ids = (l: Layout) => l.widgets.map((w) => w.id);

describe("registry and defaults", () => {
  it("has a default for every field and a valid default layout", () => {
    for (const s of SPECS) {
      const c = defaultConfig(s.type);
      for (const f of s.fields) expect(c[f.key]).toEqual(f.def);
    }
    expect(DEFAULT_LAYOUT.widgets.map((w) => w.type)).toEqual(["now", "plan", "upcoming", "tasks", "metrics", "recent"]);
    expect(new Set(ids(DEFAULT_LAYOUT)).size).toBe(DEFAULT_LAYOUT.widgets.length);
  });
  it("hands out independent copies of the default layout", () => {
    const a = freshDefault();
    a.widgets[0]!.size = 2;
    expect(DEFAULT_LAYOUT.widgets[0]!.size).toBe(1);
  });
});

describe("sanitizeConfig", () => {
  it("keeps valid values and falls back for the rest", () => {
    const c = sanitizeConfig("metrics", { period: "30", metric: "bogus", view: "models", models: ["a", "a", "b", 3], extra: "x" });
    expect(c).toEqual({ period: "30", metric: "tokens", view: "models", models: ["a", "b"] });
  });
  it("copes with garbage", () => {
    expect(sanitizeConfig("upcoming", null)).toEqual({ limit: "5", hidePaused: true });
    expect(sanitizeConfig("recent", { limit: 5, pinnedOnly: "yes", query: "x".repeat(200) })).toMatchObject({ limit: "6", pinnedOnly: false });
    expect((sanitizeConfig("recent", { query: "x".repeat(200) }).query as string).length).toBe(80);
  });
});

describe("parseLayout", () => {
  it("round-trips a layout", () => {
    const l = addWidget(freshDefault(), "server");
    expect(parseLayout(serialize(l))).toEqual(l);
  });
  it("falls back to the default when nothing usable was stored", () => {
    expect(parseLayout(null)).toEqual(DEFAULT_LAYOUT);
    expect(parseLayout("{nope")).toEqual(DEFAULT_LAYOUT);
    expect(parseLayout(JSON.stringify({ widgets: "x" }))).toEqual(DEFAULT_LAYOUT);
  });
  it("drops unknown types, duplicate ids and bad sizes, and allows an empty layout", () => {
    const l = parseLayout(JSON.stringify({ widgets: [{ id: "a", type: "metrics", size: 7 }, { id: "a", type: "now" }, { id: "b", type: "ghost" }, null, { id: "c", type: "now", size: 1 }] }));
    expect(l.widgets.map((w) => [w.id, w.type, w.size])).toEqual([["a", "metrics", 2], ["c", "now", 1]]);
    expect(parseLayout(JSON.stringify({ widgets: [] })).widgets).toEqual([]);
  });
});

describe("layout operations", () => {
  const l = freshDefault();
  it("adds with a fresh id, a default size and config", () => {
    const a = addWidget(l, "metrics");
    expect(a.widgets).toHaveLength(l.widgets.length + 1);
    expect(new Set(ids(a)).size).toBe(a.widgets.length);
    expect(a.widgets.at(-1)).toMatchObject({ type: "metrics", size: 2 });
    expect(l.widgets).toHaveLength(6);
  });
  it("removes, moves by one and by drop", () => {
    expect(ids(removeWidget(l, "w2"))).toEqual(["w1", "w3", "w4", "w5", "w6"]);
    expect(ids(moveWidget(l, "w3", -1)).slice(0, 3)).toEqual(["w1", "w3", "w2"]);
    expect(moveWidget(l, "w1", -1)).toBe(l);
    expect(moveWidget(l, "w6", 1)).toBe(l);
    expect(ids(moveBefore(l, "w5", "w2"))).toEqual(["w1", "w5", "w2", "w3", "w4", "w6"]);
    expect(ids(moveBefore(l, "w1", "w6"))).toEqual(["w2", "w3", "w4", "w5", "w1", "w6"]);
    expect(moveBefore(l, "w1", "w1")).toBe(l);
    expect(moveBefore(l, "zz", "w1")).toBe(l);
  });
  it("resizes and updates a config through the validation", () => {
    expect(resizeWidget(l, "w1", 2).widgets[0]!.size).toBe(2);
    const c = setConfig(l, "w5", { period: "90", metric: "nope" });
    expect(c.widgets[4]!.config).toMatchObject({ period: "90", metric: "tokens" });
  });
  it("lists what can still be added: single-instance widgets only once", () => {
    expect(addable(l).map((s) => s.type)).toEqual(["upcoming", "tasks", "metrics", "spend", "recent", "server", "feed"]);
    expect(addable(addWidget(l, "server")).map((s) => s.type)).not.toContain("server");
    expect(addWidget(l, "now")).toBe(l);
    expect(addWidget(l, "metrics").widgets.filter((w) => w.type === "metrics")).toHaveLength(2);
  });
  it("drops a second instance of a single-instance widget when reading", () => {
    const parsed = parseLayout(JSON.stringify({ widgets: [{ id: "a", type: "now" }, { id: "b", type: "now" }] }));
    expect(parsed.widgets.map((w) => w.id)).toEqual(["a"]);
  });
});

describe("aloneOnRow", () => {
  it("says which half widgets have no neighbour, in the middle as at the end", () => {
    const of = (...sizes: number[]) => aloneOnRow(sizes.map((size) => ({ size }))).flatMap((a, i) => (a ? [i] : []));
    expect([of(), of(1), of(1, 1), of(2), of(1, 1, 2, 1), of(1, 2, 1, 1), of(1, 2, 2, 1)]).toEqual([[], [0], [], [], [3], [0], [0, 3]]);
  });
});
