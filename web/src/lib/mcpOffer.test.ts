import { describe, expect, it } from "vitest";
import { leftOutText } from "./mcpOffer";

describe("leftOutText", () => {
  it("ne dit rien quand les outils sont proposés", () => {
    expect(leftOutText(null)).toBeNull();
    expect(leftOutText(undefined)).toBeNull();
    expect(leftOutText("inconnu")).toBeNull();
  });
  it("explique chaque raison", () => {
    expect(leftOutText("untested")).toContain("Tester");
    expect(leftOutText("stale")).toContain("Tester");
    expect(leftOutText("health:failed")).toContain("failed");
  });
  it("chiffre le budget en Ko", () => {
    const t = leftOutText("budget:38912:24576") ?? "";
    expect(t).toContain("38 Ko");
    expect(t).toContain("24 Ko");
    expect(t).toContain("max_schema_bytes_per_session");
  });
});
