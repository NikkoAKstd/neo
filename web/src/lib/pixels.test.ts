import { describe, expect, it } from "vitest";
import { ALL_LAYERS, GRID, OPTIONS, PARTS, cleanSpec, defaultSpec, pixels, randomSpec } from "./pixels";

describe("pixels", () => {
  it("peint dans la grille et cerne le personnage", () => {
    const p = pixels(defaultSpec("coder"));
    expect(p.length).toBeGreaterThan(200);
    expect(p.every((q) => q.x >= 0 && q.y >= 0 && q.x < GRID && q.y < GRID)).toBe(true);
    expect(p.some((q) => q.c === "#1d1924")).toBe(true);
    expect(p.every((q) => /^#[0-9a-f]{6}$/.test(q.c))).toBe(true);
    expect(new Set(p.map((q) => `${q.x},${q.y}`)).size).toBe(p.length);
  });
  it("est symétrique pour un visage sans accessoire asymétrique", () => {
    const set = new Set(pixels({ ...defaultSpec("x"), accessory: "none", hair: "short" }).map((q) => `${q.x},${q.y}`));
    for (const k of set) {
      const [x, y] = k.split(",").map(Number);
      expect(set.has(`${GRID - 1 - x!},${y}`)).toBe(true);
    }
  });
  it("garde un défaut stable par nom, corrige le reste", () => {
    expect(defaultSpec("a")).toEqual(defaultSpec("a"));
    expect(defaultSpec("a")).not.toEqual(defaultSpec("zzz-other"));
    expect(cleanSpec({ hair: "nope", face: "cool" })).toMatchObject({ hair: "short", face: "cool" });
    expect(cleanSpec(null).outfit).toBe("amber");
  });
  it("rend chaque choix de chaque partie sans sortir de la grille", () => {
    const base = defaultSpec("t");
    for (const k of PARTS) {
      for (const v of OPTIONS[k]) {
        const p = pixels({ ...base, [k]: v });
        expect(p.length).toBeGreaterThan(150);
        expect(p.every((q) => q.x < GRID && q.y < GRID)).toBe(true);
      }
    }
    expect(pixels(randomSpec(() => 0.3)).length).toBeGreaterThan(60);
  });
  it("a des cartes de 12 caractères (demi-rangée) ou 24 (rangée entière)", () => {
    for (const l of ALL_LAYERS) for (const r of l.rows) expect([0, GRID / 2, GRID]).toContain(r.length);
  });
});
