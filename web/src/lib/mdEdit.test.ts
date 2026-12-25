import { describe, expect, it } from "vitest";
import { codeBlock, heading, link, numberLines, prefixLines, wrap } from "./mdEdit";

describe("wrap", () => {
  it("wraps the selection and unwraps it the second time", () => {
    const a = wrap("un mot ici", 3, 6, "**");
    expect(a.text).toBe("un **mot** ici");
    expect(a.text.slice(a.start, a.end)).toBe("mot");
    const b = wrap(a.text, a.start, a.end, "**");
    expect(b.text).toBe("un mot ici");
    expect(b.text.slice(b.start, b.end)).toBe("mot");
  });
  it("inserts a placeholder when nothing is selected", () => {
    const a = wrap("x", 1, 1, "*", "*", "texte");
    expect(a.text).toBe("x*texte*");
    expect(a.text.slice(a.start, a.end)).toBe("texte");
  });
});

describe("prefixLines", () => {
  it("prefixes every line touched and removes it when all have it", () => {
    const a = prefixLines("a\nb\nc", 0, 3, "- ");
    expect(a.text).toBe("- a\n- b\nc");
    const b = prefixLines(a.text, 0, a.end, "- ");
    expect(b.text).toBe("a\nb\nc");
  });
  it("only touches the lines of the selection", () => {
    expect(prefixLines("a\nb\nc", 2, 2, "> ").text).toBe("a\n> b\nc");
  });
});

describe("numberLines", () => {
  it("numbers and un-numbers", () => {
    const a = numberLines("a\nb", 0, 3);
    expect(a.text).toBe("1. a\n2. b");
    expect(numberLines(a.text, 0, a.end).text).toBe("a\nb");
  });
});

describe("heading", () => {
  it("sets, changes and removes a heading level", () => {
    expect(heading("titre", 0, 2).text).toBe("## titre");
    expect(heading("## titre", 3, 1).text).toBe("# titre");
    expect(heading("## titre", 3, 2).text).toBe("titre");
    expect(heading("a\nb", 2, 3).text).toBe("a\n### b");
  });
});

describe("link and codeBlock", () => {
  it("builds a link around the selection, selecting the address", () => {
    const l = link("voir doc ici", 5, 8);
    expect(l.text).toBe("voir [doc](https://) ici");
    expect(l.text.slice(l.start, l.end)).toBe("https://");
  });
  it("fences a code block", () => {
    const c = codeBlock("x = 1", 0, 5);
    expect(c.text).toBe("```\nx = 1\n```");
    expect(c.text.slice(c.start, c.end)).toBe("x = 1");
  });
});
