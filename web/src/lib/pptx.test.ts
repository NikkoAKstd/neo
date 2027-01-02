import { describe, expect, it } from "vitest";
import { presentation, slideXml, slides, withTemplate } from "./pptx";

describe("a Markdown text as a presentation", () => {
  it("starts a slide at each first or second level heading and at a rule", () => {
    const out = slides("Intro\n\n# One\n- a\n  - **b**\n### Sub\n---\nmore\n## Two\n```\n# code\n```", "plan");
    expect(out.map((s) => s.title)).toEqual(["plan", "One", "One", "Two"]);
    expect(out[1]!.lines).toEqual([
      { text: "a", kind: "item", level: 0 },
      { text: "b", kind: "item", level: 1 },
      { text: "Sub", kind: "head", level: 0 },
    ]);
    expect(out[3]!.lines).toEqual([{ text: "# code", kind: "code", level: 0 }]);
  });

  it("continues a long list and gives a table its own slide", () => {
    const long = Array.from({ length: 23 }, (_, i) => `- ${i}`).join("\n");
    expect(slides(`# L\n${long}`, "n").map((s) => s.lines.length)).toEqual([10, 10, 3]);
    const out = slides("# T\n| a | b |\n|---|---|\n| 1 | 2 |\nafter", "n");
    expect(out).toHaveLength(2);
    expect(out[0]!.table).toEqual([["a", "b"], ["1", "2"]]);
    expect(out[1]!.lines[0]!.text).toBe("after");
  });

  it("takes the colours and fonts of a company template, and nothing else", () => {
    const theme = withTemplate('<a:theme><a:themeElements><a:clrScheme name="acme"><a:dk1/></a:clrScheme><a:fontScheme name="house"><a:majorFont/></a:fontScheme><a:fmtScheme name="other"/></a:themeElements></a:theme>');
    expect(theme).toContain('<a:clrScheme name="acme">');
    expect(theme).toContain('<a:fontScheme name="house">');
    expect(theme).toContain('<a:fmtScheme name="neo">');
    expect(withTemplate("<a:theme></a:theme>")).toContain('<a:clrScheme name="neo">');
  });

  it("escapes what XML reads and makes an archive with its parts", () => {
    expect(slideXml({ title: "<a:p> & co", lines: [] })).toContain("&lt;a:p&gt; &amp; co");
    const text = new TextDecoder().decode(presentation("# A\n# B", "n"));
    expect(text.startsWith("PK")).toBe(true);
    for (const part of ["ppt/presentation.xml", "ppt/slideMasters/slideMaster1.xml", "ppt/theme/theme1.xml", "ppt/slides/slide2.xml"]) expect(text).toContain(part);
  });
});
