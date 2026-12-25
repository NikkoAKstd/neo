import { describe, expect, it } from "vitest";
import { applyArgs, parseResult, planOf, progress, tree, type Step } from "./plan";

const s = (id: string, status: Step["status"] = "pending", extra: Partial<Step> = {}): Step => ({ id, content: `étape ${id}`, status, ...extra });
const todo = (id: string, status?: string, extra: Record<string, unknown> = {}) => ({ id, content: `étape ${id}`, ...(status ? { status } : {}), ...extra });

describe("applyArgs", () => {
  it("replaces the list, normalising statuses and missing text", () => {
    const l = applyArgs([], { todos: [todo("1", "completed"), { id: "2" }, "oops"] });
    expect(l.map((x) => [x.id, x.status])).toEqual([["1", "completed"], ["2", "pending"], ["?", "pending"]]);
    expect(l[1]?.content).toBe("(no description)");
  });
  it("keeps the last of duplicated ids, in its position", () => {
    const l = applyArgs([], { todos: [todo("1", "pending"), todo("2"), todo("1", "completed")] });
    expect(l.map((x) => `${x.id}:${x.status}`)).toEqual(["2:pending", "1:completed"]);
  });
  it("lifts the active step before an earlier pending one (flat lists only)", () => {
    const l = applyArgs([], { todos: [todo("1", "completed"), todo("2", "pending"), todo("3", "in_progress")] });
    expect(l.map((x) => x.id)).toEqual(["1", "3", "2"]);
    const nested = applyArgs([], { todos: [todo("1", "pending"), todo("2", "in_progress", { parent: "1" })] });
    expect(nested.map((x) => x.id)).toEqual(["1", "2"]);
  });
  it("merges by id: updates fields, adds new items, ignores items without id", () => {
    const before = [s("1", "in_progress"), s("2")];
    const l = applyArgs(before, { merge: true, todos: [{ id: "1", status: "completed" }, todo("3", "pending"), { content: "sans id" }, { id: "2", status: "nope" }] });
    expect(l.map((x) => `${x.id}:${x.status}`)).toEqual(["1:completed", "2:pending", "3:pending"]);
    expect(l[0]?.content).toBe("étape 1");
  });
  it("reads without changing when todos is absent", () => {
    const before = [s("1")];
    expect(applyArgs(before, {})).toBe(before);
    expect(applyArgs(before, undefined)).toBe(before);
  });
  it("drops dangling parents and breaks cycles", () => {
    const l = applyArgs([], { todos: [todo("a", "pending", { parent: "zz" }), todo("b", "pending", { parent: "c" }), todo("c", "pending", { parent: "b" })] });
    expect(l.find((x) => x.id === "a")?.parent).toBeUndefined();
    expect(l.filter((x) => x.parent).length).toBeLessThan(2);
  });
});

describe("parseResult and planOf", () => {
  const payload = { todos: [todo("1", "completed"), todo("2", "in_progress")], revision: 2, summary: {} };
  it("reads the server's list from a JSON string, an output object or an object", () => {
    for (const r of [JSON.stringify(payload), { output: JSON.stringify(payload) }, payload]) expect(parseResult(r)?.map((x) => x.id)).toEqual(["1", "2"]);
    expect(parseResult("pas du json")).toBeNull();
    expect(parseResult({ error: "x" })).toBeNull();
    expect(parseResult(undefined)).toBeNull();
  });
  it("ignores a failed call", () => {
    const items = [
      { id: 1, kind: "tool", name: "todo_list", args: { todos: [todo("1")] } },
      { id: 2, kind: "tool", name: "todo_list", args: { todos: [todo("9"), todo("8")] }, result: { output: "", exit_code: -1, error: "invalid" } },
    ];
    expect(planOf(items).current.map((x) => x.id)).toEqual(["1"]);
  });
  it("prefers the result, falls back to replaying the arguments, per call", () => {
    const items = [
      { id: 1, kind: "tool", name: "bash" },
      { id: 2, kind: "tool", name: "todo_list", args: { todos: [todo("1"), todo("2")] } },
      { id: 3, kind: "tool", name: "todo_list", args: { merge: true, todos: [{ id: "1", status: "completed" }] } },
      { id: 4, kind: "tool", name: "todo_list", args: {}, result: JSON.stringify({ todos: [todo("9", "in_progress")] }) },
    ];
    const p = planOf(items);
    expect(p.at.get(2)?.map((x) => x.status)).toEqual(["pending", "pending"]);
    expect(p.at.get(3)?.map((x) => x.status)).toEqual(["completed", "pending"]);
    expect(p.current.map((x) => x.id)).toEqual(["9"]);
    expect(p.at.has(1)).toBe(false);
  });
});

describe("progress and tree", () => {
  it("counts done over live steps and finds the active one", () => {
    const steps = [s("1", "completed"), s("2", "in_progress"), s("3"), s("4", "cancelled")];
    const p = progress(steps);
    expect(p).toMatchObject({ done: 1, total: 3, cancelled: 1, finished: false });
    expect(p.active?.id).toBe("2");
  });
  it("is finished when nothing is pending or running", () => {
    expect(progress([s("1", "completed"), s("2", "cancelled")]).finished).toBe(true);
    expect(progress([]).finished).toBe(false);
  });
  it("nests sub-steps under their parent", () => {
    const t = tree([s("1"), s("1a", "pending", { parent: "1" }), s("1b", "pending", { parent: "1" }), s("2")]);
    expect(t.map((n) => n.id)).toEqual(["1", "2"]);
    expect(t[0]?.children.map((n) => n.id)).toEqual(["1a", "1b"]);
  });
});
