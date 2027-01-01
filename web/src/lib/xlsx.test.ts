import { writeFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { asDate, asNumber, csvTable, markdownTables, workbook } from "./xlsx";

const text = `# Budget

| Poste | Montant | Date |
|---|---:|---|
| **Loyer** | 1 200,50 | 2027-01-31 |
| a \\| b | =1+1 |

\`\`\`
| not | a table |
|---|---|
\`\`\`
`;

describe("xlsx", () => {
  it("reads the tables of a document, not those of its code", () => {
    expect(markdownTables(text)).toEqual([[["Poste", "Montant", "Date"], ["Loyer", "1 200,50", "2027-01-31"], ["a | b", "=1+1", ""]]]);
  });
  it("reads CSV with quotes and semicolons", () => {
    expect(csvTable('a;b\n"x;y";"he said ""no"""\n')).toEqual([["a", "b"], ["x;y", 'he said "no"']]);
  });
  it("keeps codes as texts", () => {
    expect([asNumber("1 200,50"), asNumber("-3.5"), asNumber("0012"), asNumber("1,234.5"), asNumber("=1+1")]).toEqual([1200.5, -3.5, null, null, null]);
    expect([asDate("2027-01-31"), asDate("2027-02-31")]).toEqual([46418, null]);
  });
  it("writes a number as a number and never a formula", () => {
    const bytes = workbook(markdownTables(text));
    if (process.env.XLSX_OUT) writeFileSync(process.env.XLSX_OUT, bytes);
    const s = new TextDecoder().decode(bytes);
    expect(s).toContain("<v>1200.5</v>");
    expect(s).toContain('<t xml:space="preserve">=1+1</t>');
    expect(s).not.toContain("<f>");
  });
});
