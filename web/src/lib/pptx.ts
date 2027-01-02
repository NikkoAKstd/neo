// A Markdown text as a PowerPoint presentation, made in the browser: no model, no service. A first or second level
// heading (or a rule) starts a slide; lists, paragraphs and code fill it; a table has a slide of its own.
// Tested in pptx.test.ts.
import { cells, plain, xml, zip } from "./xlsx";

const HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>';
const A = "http://schemas.openxmlformats.org/drawingml/2006/main";
const P = "http://schemas.openxmlformats.org/presentationml/2006/main";
const REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG = "http://schemas.openxmlformats.org/package/2006/relationships";
const TYPE = "application/vnd.openxmlformats-officedocument";
const NS = `xmlns:a="${A}" xmlns:r="${REL}" xmlns:p="${P}"`;

export type Line = { text: string; kind: "item" | "text" | "head" | "code"; level: number };
export type Slide = { title: string; lines: Line[]; table?: string[][] };

/** Lines one slide holds; what follows goes to another one with the same title. */
const PER_SLIDE = 10;
const ROWS_PER_SLIDE = 12;

const SEPARATOR = /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/;
const ITEM = /^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$/;

export function slides(text: string, name: string): Slide[] {
  const out: Slide[] = [];
  let title = name;
  let current: Slide | null = null;
  const add = (line: Line) => {
    if (!current || current.lines.length >= PER_SLIDE) out.push((current = { title, lines: [] }));
    current.lines.push(line);
  };
  const lines = text.split(/\r?\n/);
  let open: string[] = [];
  const flush = () => {
    if (open.length) add({ text: plain(open.join(" ")), kind: "text", level: 0 });
    open = [];
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i]!;
    const fence = /^\s*(```+|~~~+)/.exec(line)?.[1];
    const heading = /^(#{1,6})\s+(.*?)\s*#*\s*$/.exec(line);
    const item = ITEM.exec(line);
    if (fence) {
      flush();
      for (i++; i < lines.length && !lines[i]!.trim().startsWith(fence); i++) add({ text: lines[i]!, kind: "code", level: 0 });
    } else if (heading && heading[1]!.length <= 2) {
      flush();
      title = plain(heading[2]!);
      out.push((current = { title, lines: [] }));
    } else if (heading) {
      flush();
      add({ text: plain(heading[2]!), kind: "head", level: 0 });
    } else if (line.includes("|") && SEPARATOR.test(lines[i + 1] ?? "") && (lines[i + 1] ?? "").includes("-")) {
      flush();
      const head = cells(line);
      const rows: string[][] = [];
      for (i += 2; i < lines.length && lines[i]!.includes("|"); i++) rows.push(cells(lines[i]!));
      i--;
      // The slide of this title that has nothing yet takes the table.
      const last = out[out.length - 1];
      if (last && last === current && !last.lines.length && !last.table) out.pop();
      for (let at = 0; at === 0 || at < rows.length; at += ROWS_PER_SLIDE) out.push({ title, lines: [], table: [head, ...rows.slice(at, at + ROWS_PER_SLIDE)] });
      current = null;
    } else if (/^\s*([-*_])(\s*\1){2,}\s*$/.test(line)) {
      flush();
      current = null;
    } else if (item) {
      flush();
      add({ text: plain(item[3]!), kind: "item", level: Math.min(4, Math.floor(item[1]!.replace(/\t/g, "  ").length / 2)) });
    } else if (!line.trim()) flush();
    else open.push(line.trim().replace(/^>\s?/, ""));
  }
  flush();
  return out.length ? out : [{ title: name, lines: [] }];
}

/** One run; `attributes` and `inner` go on its properties. */
const run = (text: string, attributes = "", inner = "") => `<a:r><a:rPr lang="en-US"${attributes} dirty="0">${inner}</a:rPr><a:t>${xml(text)}</a:t></a:r>`;

function paragraph(line: Line): string {
  if (line.kind === "item") return `<a:p><a:pPr lvl="${line.level}"/>${run(line.text)}</a:p>`;
  const content = !line.text ? "" : line.kind === "code" ? run(line.text, "", '<a:latin typeface="Consolas"/>') : run(line.text, line.kind === "head" ? ' b="1"' : "");
  return `<a:p><a:pPr marL="0" indent="0"><a:buNone/></a:pPr>${content}</a:p>`;
}

const GROUP = '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>';

const place = (x: number, y: number, cx: number, cy: number) => `<a:xfrm><a:off x="${x}" y="${y}"/><a:ext cx="${cx}" cy="${cy}"/></a:xfrm>`;

const shape = (id: number, name: string, ph: string, props: string, paragraphs: string) =>
  `<p:sp><p:nvSpPr><p:cNvPr id="${id}" name="${name}"/><p:cNvSpPr/><p:nvPr><p:ph ${ph}/></p:nvPr></p:nvSpPr><p:spPr>${props}</p:spPr><p:txBody><a:bodyPr><a:normAutofit/></a:bodyPr><a:lstStyle/>${paragraphs}</p:txBody></p:sp>`;

function table(rows: string[][]): string {
  const width = rows[0]!.length;
  const column = Math.floor(10515600 / width);
  const cell = (text: string, head: boolean) =>
    `<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p>${text ? run(text, ` sz="1400"${head ? ' b="1"' : ""}`) : ""}</a:p></a:txBody><a:tcPr>${["L", "R", "T", "B"].map((s) => `<a:ln${s} w="6350"><a:solidFill><a:srgbClr val="999999"/></a:solidFill></a:ln${s}>`).join("")}</a:tcPr></a:tc>`;
  return `<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="3" name="Table"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="838200" y="1825625"/><a:ext cx="${column * width}" cy="${370840 * rows.length}"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr firstRow="1"/><a:tblGrid>${`<a:gridCol w="${column}"/>`.repeat(width)}</a:tblGrid>${rows.map((r, i) => `<a:tr h="370840">${Array.from({ length: width }, (_, k) => cell(r[k] ?? "", i === 0)).join("")}</a:tr>`).join("")}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>`;
}

export function slideXml(s: Slide): string {
  const title = shape(2, "Title", 'type="title"', "", `<a:p>${run(s.title)}</a:p>`);
  const content = s.table ? table(s.table) : s.lines.length ? shape(3, "Content", 'idx="1"', "", s.lines.map(paragraph).join("")) : "";
  return `${HEAD}<p:sld ${NS}><p:cSld><p:spTree>${GROUP}${title}${content}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>`;
}

const rels = (targets: Array<[string, string]>) =>
  `${HEAD}<Relationships xmlns="${PKG}">${targets.map(([type, target], i) => `<Relationship Id="rId${i + 1}" Type="${REL}/${type}" Target="${target}"/>`).join("")}</Relationships>`;

const TITLE_AT = place(838200, 365125, 10515600, 1325563);
const BODY_AT = place(838200, 1825625, 10515600, 4351338);
const boxes = shape(2, "Title", 'type="title"', TITLE_AT, "<a:p/>") + shape(3, "Content", 'type="body" idx="1"', BODY_AT, "<a:p/>");

const level = (n: number) =>
  `<a:lvl${n + 1}pPr marL="${228600 + n * 457200}" indent="-228600"><a:buFont typeface="Arial"/><a:buChar char="&#8226;"/><a:defRPr sz="${[2400, 2000, 1800, 1600, 1600][n]}"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill><a:latin typeface="+mn-lt"/></a:defRPr></a:lvl${n + 1}pPr>`;

const MASTER = `${HEAD}<p:sldMaster ${NS}><p:cSld><p:spTree>${GROUP}${boxes}</p:spTree></p:cSld><p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/><p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst><p:txStyles><p:titleStyle><a:lvl1pPr><a:defRPr sz="3600" b="1"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill><a:latin typeface="+mj-lt"/></a:defRPr></a:lvl1pPr></p:titleStyle><p:bodyStyle>${[0, 1, 2, 3, 4].map(level).join("")}</p:bodyStyle><p:otherStyle/></p:txStyles></p:sldMaster>`;

const LAYOUT = `${HEAD}<p:sldLayout ${NS} type="obj"><p:cSld name="Title and Content"><p:spTree>${GROUP}${boxes}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>`;

const colour = (name: string, value: string) => `<a:${name}><a:srgbClr val="${value}"/></a:${name}>`;
const font = (name: string) => `<a:${name}><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/></a:${name}>`;
const FILL = '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>';
const COLOURS = [["dk1", "000000"], ["lt1", "FFFFFF"], ["dk2", "44546A"], ["lt2", "E7E6E6"], ["accent1", "4472C4"], ["accent2", "ED7D31"], ["accent3", "A5A5A5"], ["accent4", "FFC000"], ["accent5", "5B9BD5"], ["accent6", "70AD47"], ["hlink", "0563C1"], ["folHlink", "954F72"]] as const;

// PowerPoint refuses a theme without its three fills, lines, effects and backgrounds.
const THEME = `${HEAD}<a:theme xmlns:a="${A}" name="neo"><a:themeElements><a:clrScheme name="neo">${COLOURS.map(([n, v]) => colour(n, v)).join("")}</a:clrScheme><a:fontScheme name="neo">${font("majorFont")}${font("minorFont")}</a:fontScheme><a:fmtScheme name="neo"><a:fillStyleLst>${FILL.repeat(3)}</a:fillStyleLst><a:lnStyleLst>${`<a:ln w="6350">${FILL}</a:ln>`.repeat(3)}</a:lnStyleLst><a:effectStyleLst>${"<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3)}</a:effectStyleLst><a:bgFillStyleLst>${FILL.repeat(3)}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>`;

/** Our theme with the colours and the fonts of a company template; the fills and lines stay ours, which PowerPoint accepts. */
export function withTemplate(template: string): string {
  return ["clrScheme", "fontScheme"].reduce((theme, part) => {
    const found = new RegExp(`<a:${part}[\\s>][\\s\\S]*?</a:${part}>`).exec(template)?.[0];
    return found ? theme.replace(new RegExp(`<a:${part}[\\s>][\\s\\S]*?</a:${part}>`), () => found) : theme;
  }, THEME);
}

/** A presentation of a Markdown text; `name` is the title of what comes before the first heading, `template` the theme of the company's template if there is one. */
export function presentation(text: string, name: string, template?: string): Uint8Array {
  const pages = slides(text, name);
  const override = (part: string, type: string) => `<Override PartName="/ppt/${part}.xml" ContentType="${TYPE}.${type}+xml"/>`;
  return zip([
    ["[Content_Types].xml", `${HEAD}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>${override("presentation", "presentationml.presentation.main")}${override("slideMasters/slideMaster1", "presentationml.slideMaster")}${override("slideLayouts/slideLayout1", "presentationml.slideLayout")}${override("theme/theme1", "theme")}${pages.map((_, i) => override(`slides/slide${i + 1}`, "presentationml.slide")).join("")}</Types>`],
    ["_rels/.rels", rels([["officeDocument", "ppt/presentation.xml"]])],
    ["ppt/presentation.xml", `${HEAD}<p:presentation ${NS}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst>${pages.map((_, i) => `<p:sldId id="${256 + i}" r:id="rId${i + 3}"/>`).join("")}</p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>`],
    ["ppt/_rels/presentation.xml.rels", rels([["slideMaster", "slideMasters/slideMaster1.xml"], ["theme", "theme/theme1.xml"], ...pages.map((_, i): [string, string] => ["slide", `slides/slide${i + 1}.xml`])])],
    ["ppt/slideMasters/slideMaster1.xml", MASTER],
    ["ppt/slideMasters/_rels/slideMaster1.xml.rels", rels([["slideLayout", "../slideLayouts/slideLayout1.xml"], ["theme", "../theme/theme1.xml"]])],
    ["ppt/slideLayouts/slideLayout1.xml", LAYOUT],
    ["ppt/slideLayouts/_rels/slideLayout1.xml.rels", rels([["slideMaster", "../slideMasters/slideMaster1.xml"]])],
    ["ppt/theme/theme1.xml", template ? withTemplate(template) : THEME],
    ...pages.flatMap((s, i): Array<[string, string]> => [
      [`ppt/slides/slide${i + 1}.xml`, slideXml(s)],
      [`ppt/slides/_rels/slide${i + 1}.xml.rels`, rels([["slideLayout", "../slideLayouts/slideLayout1.xml"]])],
    ]),
  ]);
}
