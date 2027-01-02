import { describe, expect, it } from "vitest";
import { body, withTemplate, wordDocument } from "./docx";

describe("a Markdown text as a Word document", () => {
  it("keeps headings, lists, tables, code and emphasis", () => {
    const out = body("# Title\n\nA **bold** and `a*b` word, [a link](https://example.org).\n\n- one\n  1. two\n\n| a | b |\n|---|---|\n| 1 | x |\n\n```\n# not a heading\n```\n> said");
    expect(out).toContain('<w:pStyle w:val="Heading1"/>');
    expect(out).toContain('<w:rPr><w:b/></w:rPr><w:t xml:space="preserve">bold</w:t>');
    expect(out).toContain('<w:rStyle w:val="CodeChar"/></w:rPr><w:t xml:space="preserve">a*b</w:t>');
    expect(out).toContain(" (https://example.org)");
    expect(out).toContain('<w:ilvl w:val="0"/><w:numId w:val="1"/>');
    expect(out).toContain('<w:ilvl w:val="1"/><w:numId w:val="2"/>');
    expect(out).toContain("<w:tblHeader/>");
    expect(out).toContain('<w:pStyle w:val="Code"/></w:pPr><w:r><w:t xml:space="preserve"># not a heading</w:t>');
    expect(out).toContain('<w:pStyle w:val="Quote"/>');
  });

  it("escapes what XML reads, and a text is never markup", () => {
    expect(body("<w:p> & co")).toContain("&lt;w:p&gt; &amp; co");
  });

  it("makes an archive Word can open", () => {
    const file = wordDocument("Hello");
    const text = new TextDecoder().decode(file);
    expect(text.startsWith("PK")).toBe(true);
    for (const part of ["[Content_Types].xml", "word/document.xml", "word/styles.xml", "word/numbering.xml"]) expect(text).toContain(part);
  });
});

describe("withTemplate", () => {
  it("keeps the template's styles and adds the ones it lacks", () => {
    const out = withTemplate('<w:styles><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="theirs"/></w:style></w:styles>');
    expect(out).toContain("theirs");
    expect(out.match(/w:styleId="Heading1"/g)).toHaveLength(1);
    expect(out).toContain('w:styleId="CodeChar"');
    expect(out.endsWith("</w:styles>")).toBe(true);
  });
});
