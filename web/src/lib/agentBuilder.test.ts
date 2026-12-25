import { describe, expect, it } from "vitest";
import { buildSubagent, changed, clampOffset, lineDiff, parseOffsets, parseSubagent } from "./agentBuilder";

describe("agentBuilder", () => {
  it("round-trips a sub-agent through the form", () => {
    const f = { description: "Relit  un diff", tools: ["file", "web"], model: "fast", maxRounds: "8", role: "Tu relis." };
    const text = buildSubagent(f);
    expect(text).toBe("---\ndescription: Relit un diff\ntools: [file, web]\nmodel: fast\nmax_rounds: 8\n---\nTu relis.\n");
    expect(parseSubagent(text)).toEqual({ ...f, description: "Relit un diff" });
  });
  it("sends unknown keys to the source view", () => {
    expect(parseSubagent("---\ncolor: red\n---\nx")).toBeNull();
    expect(parseSubagent("juste un rôle")?.role).toBe("juste un rôle");
  });
  it("diffs line by line", () => {
    const d = lineDiff("a\nb\nc", "a\nB\nc");
    expect(d.map((l) => l.t + l.s)).toEqual([" a", "-b", "+B", " c"]);
    expect(changed(d)).toBe(true);
    expect(changed(lineDiff("x", "x"))).toBe(false);
  });
});

describe("disposition du canevas", () => {
  it("ignore ce qui n'est pas un décalage valide", () => {
    expect(parseOffsets(null)).toEqual({});
    expect(parseOffsets("pas du json")).toEqual({});
    expect(parseOffsets('{"a":{"x":3.4,"y":-2},"b":{"x":"1","y":2},"c":null}')).toEqual({ a: { x: 3, y: -2 } });
  });
  it("garde la boîte dans la zone", () => {
    expect(clampOffset(500, 100, 50, 0, 400)).toBe(250);
    expect(clampOffset(-500, 100, 50, 0, 400)).toBe(-100);
    expect(clampOffset(20, 100, 50, 0, 400)).toBe(20);
  });
});
