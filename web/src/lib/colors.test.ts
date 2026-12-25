import { describe, expect, it } from "vitest";
import { DEFAULTS, buildCss, contrast, mix, previewVars, readableOn, sanitize, schemeVars } from "./colors";

describe("colors", () => {
  it("keeps only #rrggbb colors of known keys", () => {
    expect(sanitize({ dark: { accent: "#AABBCC", bg: "red", evil: "#000000", text: "#fff" }, light: "x", other: { accent: "#000000" } })).toEqual({ dark: { accent: "#aabbcc" } });
    expect(sanitize(null)).toEqual({});
    expect(sanitize({ dark: { accent: "#000000;}body{display:none" } })).toEqual({});
  });

  it("measures contrast and picks a readable ink", () => {
    expect(contrast("#000000", "#ffffff")).toBeCloseTo(21, 0);
    expect(contrast(DEFAULTS.dark.text, DEFAULTS.dark.bg)).toBeGreaterThan(4.5);
    expect(readableOn("#3ddc84")).toBe("#07130c");
    expect(readableOn("#1a237e")).toBe("#ffffff");
    expect(mix("#000000", "#ffffff", 0.5)).toBe("#808080");
  });

  it("derives the related shades only from what was customized", () => {
    expect(schemeVars("dark", {})).toEqual({});
    const v = schemeVars("dark", { accent: "#5fa8ff" });
    expect(Object.keys(v).sort()).toEqual(["--accent", "--accent-deep", "--accent-ink", "--accent-ring", "--accent-soft", "--accent-text"]);
    expect(v["--accent-soft"]).toBe("rgb(95 168 255 / 0.14)");
    expect(schemeVars("dark", { panel: "#101010" })["--panel-2"]).toMatch(/^#[0-9a-f]{6}$/);
    expect(Object.keys(previewVars("light", {}))).toContain("--bg");
  });

  it("builds one sheet for each theme, the system one following the device", () => {
    expect(buildCss({})).toBe("");
    const css = buildCss({ dark: { bg: "#000000" }, light: { accent: "#2a55c9" } });
    expect(css).toContain('html:root[data-theme="dark"]{--bg:#000000');
    expect(css).toContain('@media (prefers-color-scheme: dark){html:root[data-theme="auto"]{--bg:#000000');
    expect(css).toContain('html:root[data-theme="light"]{--accent:#2a55c9');
    expect(css.indexOf('data-theme="dark"')).toBeLessThan(css.indexOf('data-theme="light"'));
    expect(buildCss({ light: { accent: "#2a55c9" } })).not.toContain('data-theme="dark"');
  });
});
