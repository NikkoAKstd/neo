import { describe, expect, it } from "vitest";
import type { Step } from "./plan";
import { addStep, buildAnswer, editStep, moveStep, parseReviewQuestion, removeStep, sameSteps } from "./planreview";

const s = (id: string, content = `étape ${id}`, extra: Partial<Step> = {}): Step => ({ id, content, status: "pending", ...extra });

describe("parseReviewQuestion", () => {
  it("reads the plan the server sends", () => {
    const r = parseReviewQuestion(JSON.stringify({ steps: [{ id: "1", content: "lire", status: "in_progress" }, { id: "2", content: "écrire", status: "pending", parent: "1" }], total: 2, first: true }));
    expect(r?.first).toBe(true);
    expect(r?.steps).toEqual([{ id: "1", content: "lire", status: "in_progress" }, { id: "2", content: "écrire", status: "pending", parent: "1" }]);
  });
  it("tolerates odd steps and refuses what is not a plan", () => {
    expect(parseReviewQuestion(JSON.stringify({ steps: [{ id: "1", content: "x", status: "bogus" }, null, { id: 3 }] }))?.steps).toEqual([{ id: "1", content: "x", status: "pending" }]);
    expect(parseReviewQuestion("pas du json")).toBeNull();
    expect(parseReviewQuestion(JSON.stringify({ steps: [] }))).toBeNull();
    expect(parseReviewQuestion(JSON.stringify({ nope: 1 }))).toBeNull();
    expect(parseReviewQuestion(JSON.stringify([1, 2]))).toBeNull();
  });
});

describe("buildAnswer", () => {
  it("builds the three answers the server reads", () => {
    expect(JSON.parse(buildAnswer({ decision: "accept" }))).toEqual({ decision: "accept" });
    expect(JSON.parse(buildAnswer({ decision: "reject", comment: "  trop large  " }))).toEqual({ decision: "reject", comment: "trop large" });
    expect(JSON.parse(buildAnswer({ decision: "reject" }))).toEqual({ decision: "reject" });
    const e = JSON.parse(buildAnswer({ decision: "edit", steps: [s("a", "x", { parent: "b" }), s("b")] }));
    expect(e.decision).toBe("edit");
    expect(e.steps).toEqual([{ id: "a", content: "x", status: "pending", parent: "b" }, { id: "b", content: "étape b", status: "pending" }]);
  });
  it("caps a long comment", () => {
    expect(JSON.parse(buildAnswer({ decision: "reject", comment: "x".repeat(3000) })).comment).toHaveLength(1000);
  });
});

describe("editing a copy", () => {
  const l = [s("1"), s("2"), s("2a", "sous-étape", { parent: "2" }), s("3")];
  it("detects changes", () => {
    expect(sameSteps(l, [...l])).toBe(true);
    expect(sameSteps(l, editStep(l, "3", "autre"))).toBe(false);
    expect(sameSteps(l, moveStep(l, "3", -1))).toBe(false);
    expect(sameSteps(l, l.slice(0, 3))).toBe(false);
  });
  it("edits, moves within bounds and adds with a free id", () => {
    expect(editStep(l, "1", "nouveau")[0]?.content).toBe("nouveau");
    expect(moveStep(l, "1", -1)).toBe(l);
    expect(moveStep(l, "3", 1)).toBe(l);
    expect(moveStep(l, "3", -1).map((x) => x.id)).toEqual(["1", "2", "3", "2a"]);
    const a = addStep(addStep(l, "  une étape  "), "autre");
    expect(a.slice(-2).map((x) => [x.id, x.content])).toEqual([["u1", "une étape"], ["u2", "autre"]]);
    expect(addStep(l, "   ")).toBe(l);
  });
  it("removes a step and lifts its sub-steps", () => {
    const r = removeStep(l, "2");
    expect(r.map((x) => x.id)).toEqual(["1", "2a", "3"]);
    expect(r.find((x) => x.id === "2a")?.parent).toBeUndefined();
    const deep = [s("a"), s("b", "b", { parent: "a" }), s("c", "c", { parent: "b" })];
    expect(removeStep(deep, "b").find((x) => x.id === "c")?.parent).toBe("a");
  });
});
