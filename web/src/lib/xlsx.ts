// The tables of a text, as an Excel workbook, made in the browser: no model, no service.
// A cell is a number, a date or a text, never a formula. Tested in xlsx.test.ts.

export type Table = string[][];

export const cells = (line: string): string[] =>
  line
    .trim()
    .replace(/^\||\|$/g, "")
    .split(/(?<!\\)\|/)
    .map((c) => plain(c.trim()));

/** What Markdown adds around the text of a cell. */
export const plain = (s: string): string =>
  s
    .replace(/<br\s*\/?>/gi, "\n")
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/(\*\*|__|~~|`)(.+?)\1/g, "$2")
    .replace(/(?<![\w*])\*(?!\s)(.+?)\*(?![\w*])/g, "$1")
    .replace(/\\([\\|`*_])/g, "$1");

/** The tables of a Markdown text; what is in a code block is not one. */
export function markdownTables(text: string): Table[] {
  const lines = text.split(/\r?\n/);
  const out: Table[] = [];
  let fence = "";
  for (let i = 0; i < lines.length; i++) {
    const mark = /^\s*(```|~~~)/.exec(lines[i] ?? "")?.[1];
    if (mark) fence = fence ? (mark === fence ? "" : fence) : mark;
    if (fence || mark) continue;
    const head = lines[i] ?? "";
    if (!head.includes("|") || !/^\s*\|?\s*:?-{1,}:?\s*(\|\s*:?-{1,}:?\s*)*\|?\s*$/.test(lines[i + 1] ?? "")) continue;
    const table = [cells(head)];
    const width = table[0]!.length;
    for (i += 2; i < lines.length && (lines[i] ?? "").includes("|"); i++) {
      const row = cells(lines[i]!);
      table.push(Array.from({ length: width }, (_, k) => row[k] ?? ""));
    }
    i--;
    out.push(table);
  }
  return out;
}

/** A CSV text (comma or semicolon, quoted fields) as a table. */
export function csvTable(text: string): Table {
  const first = text.split("\n", 1)[0] ?? "";
  const sep = first.split(";").length > first.split(",").length ? ";" : ",";
  const rows: Table = [];
  let row: string[] = [];
  let field = "";
  let quoted = false;
  for (let i = 0; i < text.length; i++) {
    const c = text[i]!;
    if (quoted) {
      if (c === '"' && text[i + 1] === '"') field += text[++i];
      else if (c === '"') quoted = false;
      else field += c;
    } else if (c === '"' && field === "") quoted = true;
    else if (c === sep) {
      row.push(field);
      field = "";
    } else if (c === "\n") {
      rows.push([...row, field.replace(/\r$/, "")]);
      row = [];
      field = "";
    } else field += c;
  }
  if (field !== "" || row.length) rows.push([...row, field.replace(/\r$/, "")]);
  return rows;
}

/** `1234.5`, `1 234,5`: a number. A code that starts with a zero, or more digits than Excel keeps: a text. */
export function asNumber(s: string): number | null {
  const t = s.trim();
  if (!/^-?(\d+(\.\d+)?|(\d{1,3}([ \u00a0\u202f]\d{3})+|\d+)(,\d+)?)$/.test(t)) return null;
  if (/^-?0\d/.test(t) || t.replace(/\D/g, "").length > 15) return null;
  return Number(t.replace(/[ \u00a0\u202f]/g, "").replace(",", "."));
}

/** `2027-01-31` as Excel counts days; anything else is not a date. */
export function asDate(s: string): number | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(s.trim());
  if (!m) return null;
  const [y, mo, d] = [Number(m[1]), Number(m[2]), Number(m[3])];
  const ms = Date.UTC(y, mo - 1, d);
  const back = new Date(ms);
  if (y < 1901 || back.getUTCMonth() !== mo - 1 || back.getUTCDate() !== d) return null;
  return (ms - Date.UTC(1899, 11, 30)) / 86_400_000;
}

export const xml = (s: string): string =>
  s
    // Characters XML does not allow.
    .replace(/[^\t\n\r\x20-\ud7ff\ue000-\ufffd\u{10000}-\u{10ffff}]/gu, "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");

const column = (i: number): string => (i < 26 ? "" : column(Math.floor(i / 26) - 1)) + String.fromCharCode(65 + (i % 26));

/** Styles: 0 none, 1 bold (headings), 2 date. */
function sheet(table: Table): string {
  const width = Math.max(1, ...table.map((r) => r.length));
  const cols = Array.from({ length: width }, (_, k) => {
    const longest = Math.max(8, ...table.map((r) => (r[k] ?? "").length));
    return `<col min="${k + 1}" max="${k + 1}" width="${Math.min(60, longest + 2)}" customWidth="1"/>`;
  }).join("");
  const rows = table.map((r, y) => {
    const line = r.map((v, x) => {
      const ref = `${column(x)}${y + 1}`;
      const num = y > 0 ? asNumber(v) : null;
      const date = y > 0 ? asDate(v) : null;
      if (num !== null) return `<c r="${ref}"><v>${num}</v></c>`;
      if (date !== null) return `<c r="${ref}" s="2"><v>${date}</v></c>`;
      return `<c r="${ref}" t="inlineStr"${y === 0 ? ' s="1"' : ""}><is><t xml:space="preserve">${xml(v.slice(0, 32_767))}</t></is></c>`;
    });
    return `<row r="${y + 1}">${line.join("")}</row>`;
  });
  return `${HEAD}<worksheet xmlns="${MAIN}"><sheetViews><sheetView workbookViewId="0"><pane ySplit="1" topLeftCell="A2" activePane="bottomLeft" state="frozen"/></sheetView></sheetViews><cols>${cols}</cols><sheetData>${rows.join("")}</sheetData></worksheet>`;
}

const HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>';
const MAIN = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const OFFICE = "application/vnd.openxmlformats-officedocument.spreadsheetml";

/** The styles: ours, or with a company theme its font, and its first accent behind the headings. */
function styles(theme: string | undefined): string {
  const name = /<a:minorFont>[\s\S]*?<a:latin [^>]*typeface="([^"<>&]+)"/.exec(theme ?? "")?.[1];
  const font = theme ? `<sz val="11"/><name val="${xml(name ?? "Calibri")}"/><scheme val="minor"/>` : '<sz val="11"/><name val="Calibri"/>';
  const heading = theme ? `<b/><color theme="0"/>${font}` : `<b/>${font}`;
  const fill = theme ? '<fill><patternFill patternType="solid"><fgColor theme="4"/><bgColor indexed="64"/></patternFill></fill>' : "";
  return `${HEAD}<styleSheet xmlns="${MAIN}"><fonts count="2"><font>${font}</font><font>${heading}</font></fonts><fills count="${theme ? 3 : 2}"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill>${fill}</fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf/></cellStyleXfs><cellXfs count="3"><xf/><xf fontId="1" applyFont="1"${theme ? ' fillId="2" applyFill="1"' : ""}/><xf numFmtId="14" applyNumberFormat="1"/></cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>`;
}

/** A workbook with one sheet per table; `theme` is the theme of the company's template if there is one. */
export function workbook(tables: Table[], theme?: string): Uint8Array {
  const n = tables.map((_, i) => i + 1);
  const files: Array<[string, string]> = [
    ["[Content_Types].xml", `${HEAD}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="${OFFICE}.sheet.main+xml"/><Override PartName="/xl/styles.xml" ContentType="${OFFICE}.styles+xml"/>${theme ? '<Override PartName="/xl/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>' : ""}${n.map((i) => `<Override PartName="/xl/worksheets/sheet${i}.xml" ContentType="${OFFICE}.worksheet+xml"/>`).join("")}</Types>`],
    ["_rels/.rels", `${HEAD}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="${REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>`],
    ["xl/workbook.xml", `${HEAD}<workbook xmlns="${MAIN}" xmlns:r="${REL}"><sheets>${n.map((i) => `<sheet name="${i}" sheetId="${i}" r:id="rId${i}"/>`).join("")}</sheets></workbook>`],
    ["xl/_rels/workbook.xml.rels", `${HEAD}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">${n.map((i) => `<Relationship Id="rId${i}" Type="${REL}/worksheet" Target="worksheets/sheet${i}.xml"/>`).join("")}<Relationship Id="rId${n.length + 1}" Type="${REL}/styles" Target="styles.xml"/>${theme ? `<Relationship Id="rId${n.length + 2}" Type="${REL}/theme" Target="theme/theme1.xml"/>` : ""}</Relationships>`],
    ["xl/styles.xml", styles(theme)],
    ...(theme ? [["xl/theme/theme1.xml", theme] as [string, string]] : []),
    ...tables.map((t, i): [string, string] => [`xl/worksheets/sheet${i + 1}.xml`, sheet(t)]),
  ];
  return zip(files);
}

const CRC = Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});

const crc32 = (data: Uint8Array): number => (data.reduce((c, b) => CRC[(c ^ b) & 255]! ^ (c >>> 8), 0xffffffff) ^ 0xffffffff) >>> 0;

/** A zip archive whose files are stored as they are. */
export function zip(files: Array<[string, string]>): Uint8Array {
  const text = new TextEncoder();
  const u16 = (v: number) => [v & 255, (v >>> 8) & 255];
  const u32 = (v: number) => [...u16(v), ...u16(v >>> 16)];
  const parts: Uint8Array[] = [];
  const central: Uint8Array[] = [];
  let at = 0;
  for (const [name, content] of files) {
    const n = text.encode(name);
    const data = text.encode(content);
    // Version 20, UTF-8 names, stored, 1 January 1980, checksum, both sizes, name length, no extra field.
    const common = [...u16(20), ...u16(0x800), ...u16(0), ...u16(0), ...u16(33), ...u32(crc32(data)), ...u32(data.length), ...u32(data.length), ...u16(n.length), ...u16(0)];
    const local = new Uint8Array([...u32(0x04034b50), ...common]);
    central.push(new Uint8Array([...u32(0x02014b50), ...u16(20), ...common, ...u16(0), ...u16(0), ...u16(0), ...u32(0), ...u32(at)]), n);
    parts.push(local, n, data);
    at += local.length + n.length + data.length;
  }
  const size = central.reduce((s, p) => s + p.length, 0);
  const end = new Uint8Array([...u32(0x06054b50), ...u32(0), ...u16(files.length), ...u16(files.length), ...u32(size), ...u32(at), ...u16(0)]);
  const all = [...parts, ...central, end];
  const out = new Uint8Array(all.reduce((s, p) => s + p.length, 0));
  let k = 0;
  for (const p of all) {
    out.set(p, k);
    k += p.length;
  }
  return out;
}
