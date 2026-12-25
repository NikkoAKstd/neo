import { describe, expect, it } from "vitest";
import { PROFILE_HUES, profileColor, profileHue } from "./profileColor";

describe("profileColor", () => {
  it("is deterministic and picks one of the six hues", () => {
    expect(profileHue("coder")).toBe(profileHue("coder"));
    for (const n of ["coder", "ops", "writer", "a", "bot-42", "é"]) expect(PROFILE_HUES).toContain(profileHue(n));
  });
  it("spreads different names over several hues", () => {
    const hues = new Set(["coder", "ops", "writer", "research", "support", "data", "infra", "docs"].map(profileHue));
    expect(hues.size).toBeGreaterThanOrEqual(3);
  });
  it("keeps the default profile neutral and never uses gold", () => {
    expect(profileColor("default")).toBe("var(--muted)");
    expect(profileColor(undefined)).toBe("var(--muted)");
    expect(profileColor("coder")).toMatch(/^oklch\(0\.74 0\.12 \d+\)$/);
    expect(PROFILE_HUES.some((h) => h >= 70 && h <= 100)).toBe(false);
  });
});
