import { describe, expect, it } from "vitest";
import { NOTHING, QUEUE_MAX, drain, enqueue, move, patchWaiting, promote, remove } from "./queue";

const q = (...t: string[]) => t.map((text, i) => ({ id: i + 1, text }));

describe("queue", () => {
  it("enqueues trimmed text at the end and ignores empty text", () => {
    expect(enqueue(q("a"), "  b ", 9)).toEqual([...q("a"), { id: 9, text: "b" }]);
    expect(enqueue(q("a"), "   ", 9)).toEqual(q("a"));
  });
  it("is bounded", () => {
    let l = q();
    for (let i = 0; i < QUEUE_MAX + 3; i++) l = enqueue(l, `m${i}`, i);
    expect(l).toHaveLength(QUEUE_MAX);
  });
  it("removes, moves and promotes", () => {
    expect(remove(q("a", "b", "c"), 2).map((x) => x.text)).toEqual(["a", "c"]);
    expect(move(q("a", "b", "c"), 3, -1).map((x) => x.text)).toEqual(["a", "c", "b"]);
    expect(move(q("a", "b", "c"), 1, -1).map((x) => x.text)).toEqual(["a", "b", "c"]);
    expect(move(q("a", "b", "c"), 3, 1).map((x) => x.text)).toEqual(["a", "b", "c"]);
    expect(promote(q("a", "b", "c"), 3).map((x) => x.text)).toEqual(["c", "a", "b"]);
    expect(promote(q("a"), 42)).toEqual(q("a"));
  });
  it("drains the first message only when the session is free", () => {
    const free = { running: false, open: true, cards: 0, paused: false };
    expect(drain(q("a", "b"), free)).toEqual({ send: { id: 1, text: "a" }, rest: [{ id: 2, text: "b" }] });
    expect(drain(q("a"), { ...free, running: true })).toBeNull();
    expect(drain(q("a"), { ...free, open: false })).toBeNull();
    expect(drain(q("a"), { ...free, cards: 1 })).toBeNull();
    expect(drain(q("a"), { ...free, paused: true })).toBeNull();
    expect(drain([], free)).toBeNull();
  });
});

describe("une file par conversation", () => {
  it("un message en attente reste dans la sienne", () => {
    let all = patchWaiting({}, "a", (w) => ({ ...w, items: q("pour a") }));
    all = patchWaiting(all, "b", (w) => ({ ...w, items: q("pour b"), paused: true }));
    expect(all["a"]).toEqual({ items: q("pour a"), paused: false });
    expect(all["b"]?.paused).toBe(true);
  });
  it("une file vidée ne laisse ni trace ni pause", () => {
    const all = patchWaiting({ a: { items: q("x"), paused: true } }, "a", (w) => ({ ...w, items: [] }));
    expect(all).toEqual({});
    expect(all["a"] ?? NOTHING).toEqual({ items: [], paused: false });
  });
});
