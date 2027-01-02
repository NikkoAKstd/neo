import { describe, expect, it } from "vitest";
import { testTemplate } from "./testTemplate";

describe("testTemplate", () => {
  it("offers three cases for the agent", () => {
    const text = testTemplate("hr");
    expect(text).toContain('profile: "hr"');
    expect(text.match(/^  - name: /gm)).toHaveLength(3);
  });
});
