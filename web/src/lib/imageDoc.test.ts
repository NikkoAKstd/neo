import { describe, expect, it } from "vitest";
import { applyLook, at, cropped, dragCrop, gripAt, innerSize, invert, isLoop, mirror, mul, newDoc, outSize, quarter, sameDoc, tilted, withInk, type Mat } from "./imageDoc";
import { filterPixels } from "./imageEdit";

const doc = () => newDoc("src", 200, 100);
const close = (p: { x: number; y: number }, x: number, y: number) => {
  expect(p.x).toBeCloseTo(x, 6);
  expect(p.y).toBeCloseTo(y, 6);
};

describe("imageDoc geometry", () => {
  it("composes and inverts", () => {
    const m: Mat = [0, 2, -2, 0, 5, 7];
    close(at(mul(invert(m), m), { x: 3, y: 4 }), 3, 4);
    close(at(mul([1, 0, 0, 1, 10, 0], m), { x: 0, y: 0 }), 15, 7);
  });
  it("turns, mirrors and crops; four turns or two mirrors bring the image back", () => {
    const r = quarter(doc(), 1);
    expect([r.w, r.h]).toEqual([100, 200]);
    close(at(r.pose.m, { x: 0, y: 0 }), 100, 0); // le coin haut gauche passe en haut à droite
    close(at(quarter(doc(), -1).pose.m, { x: 0, y: 0 }), 0, 200);
    let d = doc();
    for (let i = 0; i < 4; i++) d = quarter(d, 1);
    close(at(d.pose.m, { x: 30, y: 40 }), 30, 40);
    close(at(mirror(mirror(doc(), true), true).pose.m, { x: 30, y: 40 }), 30, 40);
    const c = cropped(doc(), { x: 20, y: 10, w: 50, h: 40 });
    expect([c.w, c.h]).toEqual([50, 40]);
    close(at(c.pose.m, { x: 20, y: 10 }), 0, 0);
  });
  it("tilts around the centre, with no empty corner unless asked", () => {
    const t = tilted(doc(), 10, false);
    close(at(t.pose.m, { x: 100, y: 50 }), t.w / 2, t.h / 2);
    expect(t.w).toBeLessThan(200);
    expect(t.w / t.h).toBeCloseTo(2, 1);
    // Chaque coin du nouveau cadre retombe dans l'image d'origine.
    for (const p of [{ x: 0, y: 0 }, { x: t.w, y: 0 }, { x: 0, y: t.h }, { x: t.w, y: t.h }]) {
      const o = at(invert(t.pose.m), p);
      expect(o.x).toBeGreaterThanOrEqual(-1e-6);
      expect(o.x).toBeLessThanOrEqual(200 + 1e-6);
      expect(o.y).toBeGreaterThanOrEqual(-1e-6);
      expect(o.y).toBeLessThanOrEqual(100 + 1e-6);
    }
    expect(tilted(doc(), 10, true).w).toBeGreaterThan(200);
    expect(innerSize(200, 100, 0)).toEqual({ w: 200, h: 100 });
    const d = doc();
    expect(tilted(d, 0, false)).toBe(d);
  });
  it("keeps marks attached to the picture, and hidden parts hidden after a tilt", () => {
    const d = withInk(doc(), { kind: "stroke", pts: [{ x: 20, y: 10 }], color: "#000", width: 2 });
    const c = cropped(d, { x: 20, y: 10, w: 50, h: 40 });
    close(at(c.ink[0]!.m, { x: 20, y: 10 }), 0, 0);
    const t = tilted(c, 20, true);
    expect(t.pose.clips).toHaveLength(1);
    close(at(t.pose.clips[0]!.m, { x: 25, y: 20 }), t.w / 2, t.h / 2);
    expect(quarter(t, 1).pose.clips).toHaveLength(1);
  });
  it("sizes the saved file", () => {
    expect(outSize({ ...doc(), scale: 50 })).toEqual({ w: 100, h: 50 });
    expect(outSize({ w: 1, h: 1, scale: 25 })).toEqual({ w: 1, h: 1 });
  });
});

describe("imageDoc look", () => {
  it("replaces a filter instead of stacking it", () => {
    const src = [200, 100, 50, 255];
    const sepia = new Uint8ClampedArray(src);
    filterPixels(sepia, 1, 1, "sepia");
    // Noir et blanc, puis sépia : le résultat est celui du sépia seul.
    const d = { ...{ ...doc(), filter: { kind: "grayscale" as const, force: 100 } }, filter: { kind: "sepia" as const, force: 100 } };
    const out = new Uint8ClampedArray(src);
    applyLook(out, 1, 1, d);
    expect([...out]).toEqual([...sepia]);
    const none = new Uint8ClampedArray(src);
    applyLook(none, 1, 1, { ...d, filter: null });
    expect([...none]).toEqual(src);
  });
  it("knows when nothing changed", () => {
    const d = doc();
    expect(sameDoc(d, { ...d, adj: { brightness: 0, contrast: 0, saturation: 0 } })).toBe(true);
    expect(sameDoc(d, { ...d, filter: { kind: "blur", force: 50 } })).toBe(false);
  });
});

describe("crop frame", () => {
  const r = { x: 20, y: 20, w: 60, h: 40 };
  it("finds what the finger holds", () => {
    expect(gripAt(r, { x: 22, y: 18 }, 6, false)).toBe("nw");
    expect(gripAt(r, { x: 80, y: 60 }, 6, false)).toBe("se");
    expect(gripAt(r, { x: 50, y: 40 }, 6, false)).toBe("move");
    expect(gripAt(r, { x: 50, y: 40 }, 6, true)).toBe("new");
    expect(gripAt(r, { x: 5, y: 90 }, 6, false)).toBe("new");
  });
  it("resizes, moves and redraws inside the image", () => {
    const o = { x: 0, y: 0 };
    expect(dragCrop(r, "se", o, { x: 500, y: 5 }, 100, 80)).toEqual({ x: 20, y: 20, w: 80, h: 45 });
    expect(dragCrop(r, "nw", o, { x: 500, y: 500 }, 100, 80)).toEqual({ x: 72, y: 52, w: 8, h: 8 });
    expect(dragCrop(r, "move", o, { x: 500, y: -500 }, 100, 80)).toEqual({ x: 40, y: 0, w: 60, h: 40 });
    expect(dragCrop(r, "new", { x: 50, y: 40 }, { x: 10, y: 90 }, 100, 80)).toEqual({ x: 10, y: 40, w: 40, h: 40 });
  });
});

describe("isLoop", () => {
  const circle = (upTo: number) => Array.from({ length: 41 }, (_, i) => ({ x: 100 + 50 * Math.cos((i / 40) * upTo * 2 * Math.PI), y: 100 + 50 * Math.sin((i / 40) * upTo * 2 * Math.PI) }));
  it("takes a circle, even not quite closed, for an outline", () => {
    expect(isLoop(circle(1), 8)).toBe(true);
    expect(isLoop(circle(0.92), 8)).toBe(true);
  });
  it("leaves a line, a half circle and a tap alone", () => {
    expect(isLoop([{ x: 0, y: 0 }, { x: 200, y: 0 }], 8)).toBe(false);
    expect(isLoop(circle(0.5), 8)).toBe(false);
    expect(isLoop([{ x: 0, y: 0 }], 8)).toBe(false);
    expect(isLoop([{ x: 0, y: 0 }, { x: 3, y: 0 }], 8)).toBe(false);
  });
});
