import { describe, expect, it } from "vitest";
import { DRAFT_MAX, draftKey, draftKeys, getDraft, setDraft, type KV } from "./drafts";

function memory(): KV {
  const m = new Map<string, string>();
  return {
    getItem: (k) => m.get(k) ?? null,
    setItem: (k, v) => void m.set(k, v),
    removeItem: (k) => void m.delete(k),
    key: (i) => [...m.keys()][i] ?? null,
    get length() {
      return m.size;
    },
  };
}

describe("drafts", () => {
  it("keeps one draft per conversation", () => {
    const kv = memory();
    setDraft(kv, "a", "bonjour");
    setDraft(kv, "b", "salut");
    expect(getDraft(kv, "a")).toBe("bonjour");
    expect(getDraft(kv, "b")).toBe("salut");
    expect(getDraft(kv, "c")).toBe("");
  });
  it("forgets an empty draft", () => {
    const kv = memory();
    setDraft(kv, "a", "x");
    setDraft(kv, "a", "  \n");
    expect(getDraft(kv, "a")).toBe("");
    expect(draftKeys(kv).size).toBe(0);
  });
  it("lists only draft keys and names the unsaved chat 'new'", () => {
    const kv = memory();
    kv.setItem("neo.theme", "dark");
    setDraft(kv, "s1", "x");
    setDraft(kv, draftKey(null), "y");
    expect([...draftKeys(kv)].sort()).toEqual(["new", "s1"]);
    expect(draftKey("s9")).toBe("s9");
  });
  it("caps a very long draft", () => {
    const kv = memory();
    setDraft(kv, "a", "x".repeat(DRAFT_MAX + 500));
    expect(getDraft(kv, "a")).toHaveLength(DRAFT_MAX);
  });
  it("survives a storage that throws", () => {
    const bad: KV = { getItem: () => { throw new Error("x"); }, setItem: () => { throw new Error("x"); }, removeItem: () => { throw new Error("x"); }, key: () => { throw new Error("x"); }, length: 1 };
    expect(() => setDraft(bad, "a", "x")).not.toThrow();
    expect(getDraft(bad, "a")).toBe("");
    expect(draftKeys(bad).size).toBe(0);
  });
});
