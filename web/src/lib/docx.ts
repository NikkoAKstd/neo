// A Markdown text as a Word document, made in the browser: no model, no service. Headings, paragraphs, lists,
// quotes, code blocks, tables and bold, italic, code and links. Tested in docx.test.ts.
import { cells, xml, zip } from "./xlsx";

const HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>';
const W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const OFFICE = "application/vnd.openxmlformats-officedocument.wordprocessingml";

type Style = { bold?: boolean; italic?: boolean; code?: boolean };

const run = (text: string, s: Style = {}): string => {
  if (!text) return "";
  const props = `${s.bold ? "<w:b/>" : ""}${s.italic ? "<w:i/>" : ""}${s.code ? '<w:rStyle w:val="CodeChar"/>' : ""}`;
  return `<w:r>${props ? `<w:rPr>${props}</w:rPr>` : ""}<w:t xml:space="preserve">${xml(text)}</w:t></w:r>`;
};

// Code first: nothing inside it is read. Then images and links, bold, italic.
const INLINE = /`([^`]+)`|!?\[([^\]]*)\]\(([^)\s]*)[^)]*\)|\*\*(.+?)\*\*|__(.+?)__|(?<![\w*])\*(?!\s)(.+?)(?<!\s)\*(?![\w*])|(?<![\w_])_(?!\s)(.+?)(?<!\s)_(?![\w_])/;

/** The runs of one line of text. */
function inline(text: string, s: Style = {}): string {
  const m = INLINE.exec(text);
  if (!m) return run(text.replace(/\\([\\|`*_#[\]()-])/g, "$1"), s);
  const [whole, code, label, url, bold, bold2, italic, italic2] = m;
  const middle =
    code !== undefined
      ? run(code, { ...s, code: true })
      : label !== undefined
        ? inline(label, s) + (url && url !== label && /^(https?|mailto):/i.test(url) ? run(` (${url})`, s) : "")
        : bold !== undefined || bold2 !== undefined
          ? inline(bold ?? bold2!, { ...s, bold: true })
          : inline(italic ?? italic2!, { ...s, italic: true });
  return inline(text.slice(0, m.index), s) + middle + inline(text.slice(m.index + whole.length), s);
}

const paragraph = (content: string, style = "", extra = ""): string =>
  `<w:p>${style || extra ? `<w:pPr>${style ? `<w:pStyle w:val="${style}"/>` : ""}${extra}</w:pPr>` : ""}${content}</w:p>`;

function table(rows: string[][]): string {
  const width = rows[0]!.length;
  const line = (r: string[], head: boolean) =>
    `<w:tr>${head ? "<w:trPr><w:tblHeader/></w:trPr>" : ""}${Array.from({ length: width }, (_, k) => `<w:tc>${paragraph(inline(r[k] ?? "", head ? { bold: true } : {}))}</w:tc>`).join("")}</w:tr>`;
  return `<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="5000" w:type="pct"/></w:tblPr><w:tblGrid>${"<w:gridCol/>".repeat(width)}</w:tblGrid>${rows.map((r, i) => line(r, i === 0)).join("")}</w:tbl><w:p/>`;
}

const SEPARATOR = /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/;
const ITEM = /^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$/;

/** The body of the document, one Word block per Markdown block. */
export function body(text: string): string {
  const lines = text.split(/\r?\n/);
  const out: string[] = [];
  let open: string[] = [];
  const flush = () => {
    if (open.length) out.push(paragraph(inline(open.join(" "))));
    open = [];
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i]!;
    const fence = /^\s*(```+|~~~+)/.exec(line)?.[1];
    if (fence) {
      flush();
      for (i++; i < lines.length && !lines[i]!.trim().startsWith(fence); i++) out.push(paragraph(run(lines[i]!), "Code"));
      continue;
    }
    const heading = /^(#{1,6})\s+(.*?)\s*#*\s*$/.exec(line);
    const item = ITEM.exec(line);
    const quote = /^\s*>\s?(.*)$/.exec(line);
    if (heading) {
      flush();
      out.push(paragraph(inline(heading[2]!), `Heading${Math.min(3, heading[1]!.length)}`));
    } else if (line.includes("|") && SEPARATOR.test(lines[i + 1] ?? "") && (lines[i + 1] ?? "").includes("-")) {
      flush();
      const rows = [cells(line)];
      for (i += 2; i < lines.length && lines[i]!.includes("|"); i++) rows.push(cells(lines[i]!));
      i--;
      out.push(table(rows));
    } else if (/^\s*([-*_])(\s*\1){2,}\s*$/.test(line)) {
      flush();
      out.push(paragraph("", "", '<w:pBdr><w:bottom w:val="single" w:sz="6" w:space="1" w:color="999999"/></w:pBdr>'));
    } else if (item) {
      flush();
      const level = Math.min(8, Math.floor(item[1]!.replace(/\t/g, "  ").length / 2));
      const number = /\d/.test(item[2]!) ? 2 : 1;
      out.push(paragraph(inline(item[3]!), "ListParagraph", `<w:numPr><w:ilvl w:val="${level}"/><w:numId w:val="${number}"/></w:numPr>`));
    } else if (quote) {
      flush();
      out.push(paragraph(inline(quote[1]!), "Quote"));
    } else if (!line.trim()) flush();
    else open.push(line.trim());
  }
  flush();
  return out.join("");
}

const style = (id: string, name: string, paragraphProps: string, runProps: string) =>
  `<w:style w:type="paragraph" w:styleId="${id}"><w:name w:val="${name}"/><w:basedOn w:val="Normal"/><w:pPr>${paragraphProps}</w:pPr><w:rPr>${runProps}</w:rPr></w:style>`;
const MONO = '<w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:cs="Consolas"/><w:sz w:val="19"/>';

const STYLES = `${HEAD}<w:styles xmlns:w="${W}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:cs="Calibri"/><w:sz w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="120"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>${[1, 2, 3].map((n) => style(`Heading${n}`, `heading ${n}`, `<w:keepNext/><w:spacing w:before="240"/><w:outlineLvl w:val="${n - 1}"/>`, `<w:b/><w:sz w:val="${[32, 28, 24][n - 1]}"/>`)).join("")}${style("ListParagraph", "List Paragraph", '<w:spacing w:after="40"/>', "")}${style("Quote", "Quote", '<w:ind w:left="567"/>', '<w:i/><w:color w:val="555555"/>')}${style("Code", "Code", '<w:spacing w:after="0"/><w:shd w:val="clear" w:fill="F2F2F2"/>', MONO)}<w:style w:type="character" w:styleId="CodeChar"><w:name w:val="Code Char"/><w:rPr>${MONO}</w:rPr></w:style><w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:tblPr><w:tblBorders>${["top", "left", "bottom", "right", "insideH", "insideV"].map((s) => `<w:${s} w:val="single" w:sz="4" w:space="0" w:color="999999"/>`).join("")}</w:tblBorders></w:tblPr></w:style></w:styles>`;

const levels = (numbered: boolean) =>
  Array.from(
    { length: 9 },
    (_, l) =>
      `<w:lvl w:ilvl="${l}"><w:start w:val="1"/><w:numFmt w:val="${numbered ? "decimal" : "bullet"}"/><w:lvlText w:val="${numbered ? `%${l + 1}.` : "\u2022"}"/><w:pPr><w:ind w:left="${720 * (l + 1)}" w:hanging="360"/></w:pPr></w:lvl>`,
  ).join("");

const NUMBERING = `${HEAD}<w:numbering xmlns:w="${W}"><w:abstractNum w:abstractNumId="1">${levels(false)}</w:abstractNum><w:abstractNum w:abstractNumId="2">${levels(true)}</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num></w:numbering>`;

/** The styles of a company template, with ours for the names it does not have. */
export function withTemplate(template: string): string {
  const end = template.lastIndexOf("</w:styles>");
  if (end < 0) return STYLES;
  const missing = (STYLES.match(/<w:style [^]*?<\/w:style>/g) ?? []).filter((s) => {
    const id = /w:styleId="([^"]+)"/.exec(s)![1]!;
    return !template.includes(`w:styleId="${id}"`);
  });
  return template.slice(0, end) + missing.join("") + template.slice(end);
}

/** A Word document of a Markdown text, in the styles of the company's template if there is one. */
export function wordDocument(text: string, template?: string): Uint8Array {
  return zip([
    ["[Content_Types].xml", `${HEAD}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="${OFFICE}.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="${OFFICE}.styles+xml"/><Override PartName="/word/numbering.xml" ContentType="${OFFICE}.numbering+xml"/></Types>`],
    ["_rels/.rels", `${HEAD}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="${REL}/officeDocument" Target="word/document.xml"/></Relationships>`],
    ["word/_rels/document.xml.rels", `${HEAD}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="${REL}/styles" Target="styles.xml"/><Relationship Id="rId2" Type="${REL}/numbering" Target="numbering.xml"/></Relationships>`],
    ["word/document.xml", `${HEAD}<w:document xmlns:w="${W}"><w:body>${body(text)}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1418" w:right="1418" w:bottom="1418" w:left="1418"/></w:sectPr></w:body></w:document>`],
    ["word/styles.xml", template ? withTemplate(template) : STYLES],
    ["word/numbering.xml", NUMBERING],
  ]);
}
