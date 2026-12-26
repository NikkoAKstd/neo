import { describe, expect, it } from "vitest";
import { readWorkflow, resumable, stages } from "./workflows";

const run = {
  run_id: "wf_1",
  title: "Release",
  status: "interrupted",
  seconds: 12,
  tokens: 40,
  note: null,
  tasks: [
    { id: "a", needs: [], status: "completed", attempts: 1, verified: true, error: null },
    { id: "c", needs: ["a", "b"], status: "pending", attempts: 0, verified: false, error: null },
    { id: "b", needs: ["a"], status: "running", attempts: 1, verified: false, error: null },
  ],
};

describe("workflows", () => {
  it("lit un graphe et refuse ce qui n'en est pas un", () => {
    expect(readWorkflow(run)?.tasks).toHaveLength(3);
    expect(readWorkflow(null)).toBeNull();
    expect(readWorkflow({ run_id: "wf_1" })).toBeNull();
  });

  it("range chaque tâche après ce qu'elle attend", () => {
    const w = readWorkflow(run)!;
    expect(stages(w.tasks).map((s) => s.map((t) => t.id))).toEqual([["a"], ["b"], ["c"]]);
  });

  it("ne reprend que ce qui n'est ni fini ni en cours", () => {
    const w = readWorkflow(run)!;
    expect(resumable(w)).toBe(true);
    expect(resumable({ ...w, status: "completed" })).toBe(false);
    expect(resumable({ ...w, status: "running" })).toBe(false);
  });
});
