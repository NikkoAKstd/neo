import { describe, expect, it } from "vitest";
import { MAX_STEPS, baseOf, push, redo, start, trim, undo } from "./history";

describe("history", () => {
  it("undoes and redoes, and a new step drops what was undone", () => {
    let h = push(push(start("a"), "b"), "c");
    h = undo(h);
    expect(h.cur.doc).toBe("b");
    expect(redo(h).cur.doc).toBe("c");
    expect(push(h, "d").next).toEqual([]);
    expect(undo(undo(undo(h))).cur.doc).toBe("a");
  });
  it("counts one step for one control, and none when it comes back", () => {
    let h = push(push(push(start(0), 1, "k"), 2, "k"), 3, "k");
    expect(h.past).toHaveLength(1);
    expect(baseOf(h, "k")).toBe(0);
    expect(undo(h).cur.doc).toBe(0);
    h = push(h, 0, "k");
    expect(h).toEqual(start(0));
  });
  it("starts a new step after an undo", () => {
    const h = push(undo(push(push(start(0), 1, "k"), 5)), 2, "k");
    expect(h.past.map((s) => s.doc)).toEqual([0, 1]);
  });
  it("is bounded in steps and in weight", () => {
    let h = start(0);
    for (let i = 1; i < 200; i++) h = push(h, i);
    expect(h.past).toHaveLength(MAX_STEPS);
    h = trim(h, (d) => d.length, 10);
    expect(h.past).toHaveLength(9);
    expect(h.cur.doc).toBe(199);
  });
});
