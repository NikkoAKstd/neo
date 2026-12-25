import { describe, expect, it } from "vitest";
import { MOD_TOKENS, modFiles, modZip, themeJson, validModName } from "./colorsMod";
import { crc32 } from "./zip";

const THEME_TOKENS_SERVER = ["bg", "panel", "panel-2", "raised", "field", "line", "line-strong", "text", "muted", "faint", "accent", "accent-ink", "accent-text"];

describe("export as a mod", () => {
  it("only offers the tokens the server accepts", () => {
    expect([...MOD_TOKENS]).toEqual(THEME_TOKENS_SERVER);
  });

  it("exports the customized themes only, with allowed tokens and plain hex colors", () => {
    expect(themeJson({})).toBeNull();
    const t = themeJson({ dark: { accent: "#5fa8ff", bg: "#101820" } })!;
    expect(Object.keys(t)).toEqual(["dark"]);
    expect(Object.keys(t.dark!).every((k) => THEME_TOKENS_SERVER.includes(k))).toBe(true);
    expect(t.dark!.accent).toBe("#5fa8ff");
    expect(t.dark!.bg).toBe("#101820");
    expect(Object.values(t.dark!).every((v) => /^#[0-9a-f]{6}$/.test(v))).toBe(true);
    expect(Object.keys(themeJson({ light: { text: "#111111" }, dark: { line: "#222222" } })!)).toEqual(["dark", "light"]);
  });

  it("builds a folder named after the plugin, with a manifest the server reads", () => {
    const files = modFiles("nuit-bleue", { dark: { accent: "#5fa8ff" } })!;
    expect(files.map((f) => f.name)).toEqual(["nuit-bleue/plugin.yaml", "nuit-bleue/theme.json"]);
    expect(files[0]!.text).toContain("name: nuit-bleue\n");
    expect(files[0]!.text).toContain("mod:\n  theme: theme.json");
    expect(JSON.parse(files[1]!.text).dark.accent).toBe("#5fa8ff");
    expect(modFiles("Nuit Bleue", { dark: { accent: "#5fa8ff" } })).toBeNull();
    expect(modFiles("nuit-bleue", {})).toBeNull();
  });

  it("validates plugin names like the server", () => {
    for (const ok of ["a", "mes-couleurs", "0abc", "a".repeat(15)]) expect(validModName(ok)).toBe(true);
    for (const bad of ["", "-a", "A", "a_b", "a".repeat(16), "a/b", "../x"]) expect(validModName(bad)).toBe(false);
  });

  it("writes a well-formed ZIP", () => {
    expect(crc32(new TextEncoder().encode("123456789"))).toBe(0xcbf43926);
    const z = modZip("x", { dark: { accent: "#5fa8ff" } })!;
    const v = new DataView(z.buffer, z.byteOffset, z.byteLength);
    expect(v.getUint32(0, true)).toBe(0x04034b50);
    expect(v.getUint32(z.length - 22, true)).toBe(0x06054b50);
    expect(v.getUint16(z.length - 22 + 10, true)).toBe(2);
  });
});
