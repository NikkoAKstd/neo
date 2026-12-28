import { describe, expect, it } from "vitest";
import { initialState, reduceEvent } from "./conversation";
import type { GatewayEvent } from "./gateway";
import { addPage, mergeTasks, nextFrom, onSubagentEvent, readTask, stepItems, type SubStep, type SubTask } from "./subagents";

const task = (id: string, over: Partial<SubTask> = {}): SubTask => ({ id, goal: id, status: "running", toolCount: 0, startedAt: 1, ...over });
const call = (id: string, status: "running" | "done" | "lost", result?: unknown): SubStep => ({ kind: "tool", id, name: "read_file", args: { path: id }, status, result });

describe("la liste des sous-agents", () => {
  it("lit une tâche, sauf celles qui ont leur propre panneau", () => {
    expect(readTask({ subagent_id: "a", delegation_id: "deleg_1", goal: "g", status: "completed", tool_count: 3, started_at: 5, ended_at: 9, summary: "s" })).toEqual({ id: "a", goal: "g", status: "completed", toolCount: 3, startedAt: 5, endedAt: 9, summary: "s" });
    for (const delegation_id of ["fan_1", "wf_1"]) expect(readTask({ subagent_id: "a", delegation_id })).toBeNull();
    expect(readTask(null)).toBeNull();
  });

  it("suit les événements d'un sous-agent, du départ à la fin", () => {
    const p = { subagent_id: "a", delegation_id: "deleg_1", goal: "g" };
    let l = onSubagentEvent([], "subagent.start", p, 10);
    l = onSubagentEvent(l, "subagent.tool", { ...p, tool_count: 2, tool_name: "shell_exec" }, 11);
    expect(l).toEqual([{ id: "a", goal: "g", status: "running", toolCount: 2, lastTool: "shell_exec", startedAt: 10 }]);
    expect(onSubagentEvent(l, "subagent.text", p, 12)).toBe(l);
    expect(onSubagentEvent(l, "subagent.start", { ...p, subagent_id: "b", delegation_id: "fan_1" }, 12)).toBe(l);
    l = onSubagentEvent(l, "subagent.complete", { ...p, tool_count: 2, status: "timeout", summary: "fini" }, 20);
    expect(l[0]).toMatchObject({ status: "timeout", endedAt: 20, summary: "fini" });
  });

  it("n'écoute que la conversation ouverte", () => {
    const s = { ...initialState(), liveId: "s1" };
    const ev = (session_id: string): GatewayEvent => ({ type: "subagent.start", session_id, payload: { subagent_id: "a", delegation_id: "deleg_1", goal: "g" } }) as GatewayEvent;
    expect(reduceEvent(s, ev("s1")).subagents).toHaveLength(1);
    expect(reduceEvent(s, ev("s2")).subagents ?? []).toHaveLength(0);
  });

  it("garde le dernier outil vu et une tâche née pendant la lecture", () => {
    const l = mergeTasks([task("new", { startedAt: 9 }), task("a", { lastTool: "patch_file" })], [task("a", { status: "completed" }), task("b", { startedAt: 3 })]);
    expect(l.map((t) => t.id)).toEqual(["new", "b", "a"]);
    expect(l[2]).toMatchObject({ status: "completed", lastTool: "patch_file" });
  });
});

describe("ce que fait un sous-agent", () => {
  it("reprend la lecture au premier appel sans résultat", () => {
    const first = addPage([], { found: true, epoch: "1", from: 0, total: 2, steps: [call("a", "done"), call("b", "running")] });
    expect(nextFrom(first)).toBe(1);
    const next = addPage(first, { found: true, epoch: "1", from: 1, total: 3, steps: [call("b", "done"), { kind: "text", text: "ok" }] });
    expect(next.map((s) => (s.kind === "tool" ? s.status : s.text))).toEqual(["done", "done", "ok"]);
    expect(nextFrom(next)).toBe(3);
    // Reparti de zéro : ce qui avait été lu disparaît.
    expect(addPage(next, { found: true, epoch: "2", from: 0, total: 1, steps: [call("c", "running")] })).toHaveLength(1);
  });

  it("montre chaque appel avec ses arguments, sa sortie et son issue", () => {
    const items = stepItems([{ kind: "text", text: "je lis" }, { kind: "told", text: "vite" }, call("a", "done", { output: "x" }), call("b", "done", { error: "refusé" }), call("c", "lost"), call("d", "running")]);
    expect(items.map((i) => (i.kind === "tool" ? i.status : i.kind))).toEqual(["assistant", "user", "ok", "error", "error", "running"]);
    expect(items[2]).toMatchObject({ args: { path: "a" }, result: { output: "x" } });
  });
});
