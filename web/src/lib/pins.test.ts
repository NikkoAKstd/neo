import { describe, expect, it } from "vitest";
import { PIN_MAX, isPinned, loadPins, resolvePin, savePins, snippet, togglePin, type KV } from "./pins";

const mem = (): KV & { data: Map<string, string> } => {
  const data = new Map<string, string>();
  return { data, getItem: (k) => data.get(k) ?? null, setItem: (k, v) => void data.set(k, v), removeItem: (k) => void data.delete(k) };
};
const msg = (id: number, role: "user" | "assistant", text: string) => ({ id, role, text });

describe("togglePin", () => {
  it("adds then removes the same message", () => {
    const a = togglePin([], msg(3, "assistant", "La commande est `cargo build --release`."));
    expect(a).toHaveLength(1);
    expect(isPinned(a, msg(3, "assistant", "La commande est `cargo build --release`."))).toBe(true);
    expect(togglePin(a, msg(3, "assistant", "La commande est `cargo build --release`."))).toEqual([]);
  });
  it("ignores empty text and caps the list", () => {
    expect(togglePin([], msg(1, "user", "   "))).toEqual([]);
    let l: ReturnType<typeof togglePin> = [];
    for (let i = 0; i < PIN_MAX + 5; i++) l = togglePin(l, msg(i, "user", `message ${i}`));
    expect(l).toHaveLength(PIN_MAX);
  });
});

describe("resolvePin", () => {
  const items = [
    { id: 1, kind: "user", text: "Question" },
    { id: 2, kind: "assistant", text: "Réponse  longue\nsur deux lignes" },
    { id: 7, kind: "assistant", text: "Autre" },
  ];
  it("finds by id and text, then by text when ids moved", () => {
    const pin = { id: 2, role: "assistant" as const, text: snippet("Réponse longue sur deux lignes") };
    expect(resolvePin(items, pin)).toBe(2);
    expect(resolvePin(items.map((i) => ({ ...i, id: i.id + 10 })), pin)).toBe(12);
  });
  it("gives null for a message that is gone or of another role", () => {
    expect(resolvePin(items, { id: 9, role: "user", text: "Disparu" })).toBeNull();
    expect(resolvePin(items, { id: 2, role: "user", text: "Réponse longue" })).toBeNull();
  });
});

describe("storage", () => {
  it("round-trips and clears", () => {
    const kv = mem();
    savePins(kv, "s1", [{ id: 1, role: "user", text: "x" }]);
    expect(loadPins(kv, "s1")).toEqual([{ id: 1, role: "user", text: "x" }]);
    savePins(kv, "s1", []);
    expect(kv.data.size).toBe(0);
  });
  it("survives garbage", () => {
    const kv = mem();
    kv.setItem("neo.pins.s1", "{nope");
    expect(loadPins(kv, "s1")).toEqual([]);
    kv.setItem("neo.pins.s2", JSON.stringify([{ id: "x" }, { id: 1, role: "user", text: "ok" }]));
    expect(loadPins(kv, "s2")).toEqual([{ id: 1, role: "user", text: "ok" }]);
  });
});
