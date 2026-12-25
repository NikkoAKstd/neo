import { describe, expect, it } from "vitest";
import { COLUMNS, normalizeColumn } from "./layout";

describe("layout", () => {
  it("accepts only the three known widths", () => {
    expect(normalizeColumn("narrow")).toBe("narrow");
    expect(normalizeColumn("wide")).toBe("wide");
    expect(normalizeColumn("normal")).toBe("normal");
    expect(normalizeColumn("huge")).toBe("normal");
    expect(normalizeColumn(null)).toBe("normal");
  });
  it("orders the widths from narrow to wide, normal being the historical 760", () => {
    const px = COLUMNS.map((c) => c.px);
    expect(px).toEqual([...px].sort((a, b) => a - b));
    expect(COLUMNS.find((c) => c.id === "normal")?.px).toBe(760);
  });
});
