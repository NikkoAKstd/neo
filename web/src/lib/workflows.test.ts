import { describe, expect, it } from "vitest";
import { readPassages, readWorkflow, resumable, stages } from "./workflows";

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

  it("rend les passages d'un graphe, redémarrage et trace perdue compris", () => {
    const piece = (o: object) => ({ kind: "workflow", work_id: "wf_1", start_us: 2_000_000, duration_us: null, status: "interrupted", after_restart: false, before: null, ...o });
    const timeline = {
      segments: [
        piece({}),
        piece({ kind: "turn", work_id: "abc" }),
        piece({ start_us: 9_000_000, duration_us: 3_000_000, status: "ok", after_restart: true, before: { state: "linked" } }),
        piece({ before: { state: "expired" } }),
      ],
    };
    const [cut, again, orphan] = readPassages(timeline, "wf_1");
    expect(cut).toEqual({ start: 2000, seconds: null, status: "interrupted", restarted: false, lost: null });
    expect(again).toEqual({ start: 9000, seconds: 3, status: "ok", restarted: true, lost: null });
    expect(orphan?.lost).toBe("expired");
    expect(readPassages(timeline, "wf_2")).toEqual([]);
    expect(readPassages(null, "wf_1")).toEqual([]);
  });

  it("ne reprend que ce qui n'est ni fini ni en cours", () => {
    const w = readWorkflow(run)!;
    expect(resumable(w)).toBe(true);
    expect(resumable({ ...w, status: "completed" })).toBe(false);
    expect(resumable({ ...w, status: "running" })).toBe(false);
  });
});
