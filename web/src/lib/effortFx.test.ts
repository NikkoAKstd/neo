import { describe, expect, it } from "vitest";
import { drawFx, fxColors, FX_STYLES, fxSpeed, normalizeFx, originalColors } from "./effortFx";
import { EFFORT_STEPS } from "./models";

describe("effortFx", () => {
  it("offers six scenes, each with its own colours", () => {
    expect(new Set(FX_STYLES.map((s) => s.colors.join())).size).toBe(6);
  });
  it("gets faster with every level and stands still without effort", () => {
    const v = ["none", ...EFFORT_STEPS].map(fxSpeed);
    expect(v[0]).toBe(0);
    v.slice(1).forEach((s, i) => expect(s).toBeGreaterThan(v[i] ?? 0));
  });
  it("clearly races on the two highest levels", () => {
    expect(fxSpeed("xhigh")).toBeGreaterThanOrEqual(2 * fxSpeed("high"));
    expect(fxSpeed("max")).toBeGreaterThanOrEqual(1.5 * fxSpeed("xhigh"));
  });
  it("forgets a scene that no longer exists and colours that are not colours", () => {
    const p = normalizeFx("warp", { ridges: ["#000000", "#111111", "#222222"], pixels: ["red", "#111111", "#222222"], old: [] });
    expect(p).toEqual({ style: "pixels", custom: { ridges: ["#000000", "#111111", "#222222"] } });
    expect(fxColors(p)).toEqual(originalColors("pixels"));
    expect(fxColors(p, "ridges")[0]).toBe("#000000");
  });
  it("draws nothing without power, and paints without failing with it", () => {
    for (const { id, colors } of FX_STYLES) {
      // Un panneau de LED a toujours autant de diodes : on y compte celles qui sont allumées.
      const count = (power: number) => {
        let n = 0;
        const fills: string[] = [];
        const c = new Proxy({}, {
          get: () => () => (n++, { addColorStop: () => undefined }),
          set: (_, key, v) => (key === "fillStyle" && fills.push(String(v)), true),
        }) as unknown as CanvasRenderingContext2D;
        drawFx(c, id, 300, 56, 200, 3, power, colors, [20, 20, 30]);
        if (id !== "pixels" || !n) return n;
        const seen = new Map<string, number>();
        for (const v of fills) seen.set(v, (seen.get(v) ?? 0) + 1);
        return fills.length - Math.max(...seen.values());
      };
      expect(count(0)).toBe(0);
      expect(count(1)).toBeGreaterThan(count(0.3));
    }
  });
});
