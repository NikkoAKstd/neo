import { describe, expect, it } from "vitest";
import { evalCase } from "./evalCase";

describe("evalCase", () => {
  it("keeps the messages and the expected words as strings", () => {
    const yaml = evalCase({ agent: "lawyer", messages: ['Is "this" legal?\ncases: []', "And that?"], expected: "article 12" });
    expect(yaml).toContain('profile: "lawyer"');
    expect(yaml).toContain('    message: "Is \\"this\\" legal?\\ncases: []"');
    expect(yaml).toContain('    then: ["And that?"]');
    expect(yaml).toContain('      contains: ["article 12"]');
    expect(yaml).not.toContain("model:");
    expect(yaml.match(/^cases:/gm)).toHaveLength(1);
  });
});
