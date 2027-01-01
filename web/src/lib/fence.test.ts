import { describe, expect, it } from "vitest";
import { fenced } from "./fence";

describe("fenced", () => {
  it("wraps a file as code of its language", () => {
    expect(fenced("a: 1\n", "yaml")).toBe("```yaml\na: 1\n```");
  });
  it("takes a longer fence than anything inside", () => {
    expect(fenced("````js\nx\n````", "markdown")).toMatch(/^`````markdown\n[\s\S]*\n`````$/);
  });
});
