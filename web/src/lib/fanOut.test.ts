import { describe, expect, it } from "vitest";
import { draftCalls } from "./draft";
import { initialState, reduceEvent } from "./conversation";
import { cellRows, drawCells, drawRain, fanActive, fanCounts, fanList, mentionsFan, readRun, type FanAgent, type FanRun, type FanStatus } from "./fanOut";

const agent = (status: FanStatus): FanAgent => ({ label: "a", status, subagent_id: null, seconds: 0, tool_count: 0, last_tool: null, tokens: 0, why: null });
const run = (...phases: FanStatus[][]): FanRun => ({
  run_id: "fan_1",
  title: "Audit",
  status: "running",
  seconds: 1,
  phases: phases.map((p, i) => ({ name: `p${i}`, agents: p.map(agent) })),
  input_tokens: 0,
  output_tokens: 0,
  notes: [],
});
/** Un contexte qui compte ses rectangles et retient leurs couleurs. */
const canvas = () => {
  const colors: string[] = [];
  const c = { fillStyle: "", fillRect: () => void colors.push(c.fillStyle) };
  return { c: c as unknown as CanvasRenderingContext2D, colors };
};

describe("mentionsFan", () => {
  it("demande le mot « mode » à côté du nom", () => {
    for (const t of ["Audite tout en mode Matrix", "use Matrix mode, please", "MODE MATRIX"]) expect(mentionsFan(t), t).toBe(true);
    for (const t of ["le film Matrix", "a matrix product", "le mode sombre et la matrix", "modes matrix"]) expect(mentionsFan(t), t).toBe(false);
  });
});

describe("une exécution", () => {
  it("compte ses agents", () => {
    const r = run(["completed", "completed", "failed"], ["running", "queued", "skipped"]);
    expect(fanCounts(r)).toEqual({ total: 6, running: 1, done: 2, missed: 2 });
    expect(fanList(r).map((a) => a.status)).toEqual(["running", "failed", "skipped", "queued", "completed", "completed"]);
    expect(fanActive(r)).toBe(true);
    expect(fanActive({ ...r, status: "stopped" })).toBe(false);
  });

  it("arrive par l'événement de sa session, et rien d'autre ne passe pour elle", () => {
    const s = { ...initialState(), liveId: "s1" };
    const payload = run(["running"]) as unknown as Record<string, unknown>;
    expect(reduceEvent(s, { type: "fan_out.update", session_id: "s1", payload }).fanRun?.run_id).toBe("fan_1");
    expect(reduceEvent(s, { type: "fan_out.update", session_id: "s2", payload }).fanRun).toBeUndefined();
    expect(readRun({ run_id: 3 })).toBeNull();
    expect(readRun(undefined)).toBeNull();
  });

  it("se règle avant le premier message, et suit `session.info`", () => {
    expect(draftCalls({ fanOut: true })).toEqual([{ key: "fan_out", value: "on" }]);
    const s = { ...initialState(), liveId: "s1", fanOut: true };
    const info = (payload: Record<string, unknown>) => reduceEvent(s, { type: "session.info", session_id: "s1", payload }).fanOut;
    expect(info({ model: "m", fan_out: true })).toBe(true);
    expect(info({ model: "m" })).toBe(false);
    expect(info({ running: true })).toBe(true);
  });
});

describe("la pluie", () => {
  const rain = (power: number, t = 5) => {
    const { c, colors } = canvas();
    drawRain(c, { w: 300, h: 60, t, power, dark: true });
    return colors;
  };
  it("tombe plus dru avec la puissance, et pareil au même instant", () => {
    expect(rain(1).length).toBeGreaterThan(rain(0).length);
    expect(rain(1)).toEqual(rain(1));
    expect(rain(1, 6)).not.toEqual(rain(1, 5));
  });

  it("donne un signe à chaque agent, et une croix de la couleur du danger à celui qui échoue", () => {
    const draw = (agents: FanStatus[]) => {
      const { c, colors } = canvas();
      drawCells(c, { w: 90, agents, seed: 0, t: 1, dark: true, danger: [255, 0, 0] });
      return colors;
    };
    expect(new Set(draw(["failed"]))).toEqual(new Set(["rgba(255,0,0,1)"]));
    for (const s of ["queued", "running", "completed"] as const) expect(draw([s]).length, s).toBeGreaterThan(4);
    expect(cellRows(7, 90)).toBe(2);
    expect(cellRows(0, 0)).toBe(1);
  });
});
