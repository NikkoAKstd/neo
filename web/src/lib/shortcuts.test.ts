import { describe, expect, it } from "vitest";
import { shortcutGroups } from "./shortcuts";

describe("shortcutGroups", () => {
  it("labels every shortcut and gives it keys", () => {
    for (const g of shortcutGroups(false)) {
      expect(g.title).toBeTruthy();
      expect(g.items.length).toBeGreaterThan(0);
      for (const s of g.items) {
        expect(s.label).toBeTruthy();
        expect(s.keys.length).toBeGreaterThan(0);
        expect(s.keys.every((k) => k.length > 0 && k.every(Boolean))).toBe(true);
      }
    }
  });
  it("uses ⌘ on Mac and Ctrl elsewhere", () => {
    const flat = (mac: boolean) => shortcutGroups(mac).flatMap((g) => g.items.flatMap((i) => i.keys.flat()));
    expect(flat(true)).toContain("⌘");
    expect(flat(true)).not.toContain("Ctrl");
    expect(flat(false)).toContain("Ctrl");
    expect(flat(false)).not.toContain("⌘");
  });
});
