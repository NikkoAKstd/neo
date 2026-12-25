import { describe, expect, it } from "vitest";
import { adjustPixels, containRect, editedName, fitWithin, outputFormat, toImagePoint, usableCrop, FILTER_KINDS, NO_ADJUST, arrowHead, filterPixels, rotatedSize } from "./imageEdit";

describe("imageEdit geometry", () => {
  it("shrinks only what is too large", () => {
    expect(fitWithin(8000, 4000, 4000)).toEqual({ w: 4000, h: 2000 });
    expect(fitWithin(800, 600, 4096)).toEqual({ w: 800, h: 600 });
  });
  it("tells a crop from a mere tap", () => {
    expect(usableCrop({ x: 0, y: 0, w: 3, h: 50 })).toBe(false);
    expect(usableCrop(null)).toBe(false);
    expect(usableCrop({ x: 0, y: 0, w: 30, h: 50 })).toBe(true);
  });
  it("maps a screen point to the image like object-fit: contain", () => {
    // 200x100 image in a 100x100 box: scale 0.5, centred vertically (25 px bands).
    expect(containRect(200, 100, 100, 100)).toEqual({ x: 0, y: 25, scale: 0.5 });
    expect(toImagePoint(50, 50, 200, 100, 100, 100)).toEqual({ x: 100, y: 50 });
    expect(toImagePoint(0, 25, 200, 100, 100, 100)).toEqual({ x: 0, y: 0 });
  });
});

describe("imageEdit colours and names", () => {
  it("leaves pixels alone with no adjustment and brightens with a positive one", () => {
    const px = new Uint8ClampedArray([100, 150, 200, 255]);
    adjustPixels(px, NO_ADJUST);
    expect(Array.from(px)).toEqual([100, 150, 200, 255]);
    adjustPixels(px, { brightness: 20, contrast: 0, saturation: 0 });
    expect(px[0]).toBeGreaterThan(100);
    expect(px[3]).toBe(255);
  });
  it("removes colour at -100 saturation", () => {
    const px = new Uint8ClampedArray([255, 0, 0, 255]);
    adjustPixels(px, { brightness: 0, contrast: 0, saturation: -100 });
    expect(px[0]).toBe(px[1]);
    expect(px[1]).toBe(px[2]);
  });
  it("picks the format and names the edited file next to the original", () => {
    expect(outputFormat("/workspace/s/images/a.JPG")).toEqual({ mime: "image/jpeg", ext: "jpg" });
    expect(outputFormat("/workspace/s/images/a.webp").mime).toBe("image/png");
    expect(editedName("/workspace/s/images/a.png", "edit", 36, "png")).toBe("/workspace/s/images/a-edit-10.png");
    expect(editedName("/workspace/s/images/a-edit-10.png", "edit", 72, "png")).toBe("/workspace/s/images/a-edit-20.png");
    expect(editedName("/workspace/s/videos/fox.mp4", "cut", 36, "webm")).toBe("/workspace/s/videos/fox-cut-10.webm");
  });
});

describe("video helpers", () => {
  it("formats a clock and picks the first supported recorder format", async () => {
    const { clock, pickRecorderMime } = await import("./imageEdit");
    expect(clock(0)).toBe("0:00.0");
    expect(clock(75.34)).toBe("1:15.3");
    expect(pickRecorderMime((m) => m === "video/webm")).toBe("video/webm");
    expect(pickRecorderMime((m) => m.includes("vp8"))).toBe("video/webm;codecs=vp8,opus");
    expect(pickRecorderMime(() => false)).toBeNull();
  });
});

describe("imageEdit filters and shapes", () => {
  const px = (r: number, g: number, b: number, a = 255) => new Uint8ClampedArray([r, g, b, a]);
  it("grayscale gives equal channels and keeps alpha", () => {
    const d = px(200, 100, 50, 77);
    filterPixels(d, 1, 1, "grayscale");
    expect(d[0]).toBe(d[1]);
    expect(d[1]).toBe(d[2]);
    expect(d[3]).toBe(77);
  });
  it("invert is its own inverse", () => {
    const d = px(10, 20, 30);
    filterPixels(d, 1, 1, "invert");
    expect([...d]).toEqual([245, 235, 225, 255]);
    filterPixels(d, 1, 1, "invert");
    expect([...d]).toEqual([10, 20, 30, 255]);
  });
  it("sepia warms (red above blue)", () => {
    const d = px(120, 120, 120);
    filterPixels(d, 1, 1, "sepia");
    expect(d[0]!).toBeGreaterThan(d[2]!);
  });
  it("blur spreads a bright pixel, sharpen keeps a flat area flat", () => {
    const w = 3, h = 3;
    const d = new Uint8ClampedArray(w * h * 4).fill(0);
    for (let i = 3; i < d.length; i += 4) d[i] = 255;
    d[4 * 4] = 255; // centre rouge
    filterPixels(d, w, h, "blur");
    expect(d[4 * 4]!).toBeLessThan(255);
    expect(d[0]!).toBeGreaterThan(0);
    const flat = new Uint8ClampedArray(w * h * 4).fill(100);
    filterPixels(flat, w, h, "sharpen");
    expect(flat[0]).toBe(100);
  });
  it("a filter at half strength is halfway, at zero it does nothing", () => {
    const d = px(200, 100, 50);
    filterPixels(d, 1, 1, "invert", 50);
    expect([...d]).toEqual([128, 128, 128, 255]);
    const same = px(200, 100, 50);
    for (const k of FILTER_KINDS) filterPixels(same, 1, 1, k, 0);
    expect([...same]).toEqual([200, 100, 50, 255]);
  });
  it("blurs the same share of the image whatever its resolution", () => {
    // Un bord franc au milieu : à quelle fraction de la largeur le dégradé atteint-il encore un quart ?
    const spread = (w: number) => {
      const d = new Uint8ClampedArray(w * 4).fill(255);
      for (let x = 0; x < w / 2; x++) d.set([0, 0, 0], x * 4);
      filterPixels(d, w, 1, "blur");
      let x = 0;
      while (d[x * 4]! < 64) x++;
      return (w / 2 - x) / w;
    };
    expect(spread(4000)).toBeCloseTo(spread(1000), 2);
    expect(spread(1000)).toBeGreaterThan(0.004);
  });
  it("vignette darkens corners, not the centre", () => {
    const w = 9, h = 9;
    const d = new Uint8ClampedArray(w * h * 4).fill(200);
    filterPixels(d, w, h, "vignette");
    expect(d[0]!).toBeLessThan(d[(4 * w + 4) * 4]!);
    expect(d[(4 * w + 4) * 4]).toBe(200);
  });
  it("rotatedSize: 90° swaps, 0° keeps, 45° grows", () => {
    expect(rotatedSize(100, 50, 90)).toEqual({ w: 50, h: 100 });
    expect(rotatedSize(100, 50, 0)).toEqual({ w: 100, h: 50 });
    expect(rotatedSize(100, 100, 45).w).toBe(141);
  });
  it("arrowHead sits behind the tip", () => {
    const [p, q] = arrowHead({ x: 0, y: 0 }, { x: 100, y: 0 }, 10);
    expect(p.x).toBeLessThan(100);
    expect(p.y).toBeCloseTo(-q.y);
  });
});
