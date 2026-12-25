import { describe, expect, it } from "vitest";
import type { Item } from "./conversation";
import { groupItems, summarize, summaryLine, type ToolItem } from "./toolgroups";

const tool = (id: number, name: string, status: ToolItem["status"] = "ok", durationS?: number): ToolItem => ({ kind: "tool", id, toolId: `t${id}`, name, context: "", status, durationS });
const text = (id: number): Item => ({ kind: "assistant", id, text: "x", reasoning: "", streaming: false });

describe("groupItems", () => {
  it("keeps a lone tool as it is and groups runs of two or more", () => {
    const b = groupItems([text(1), tool(2, "a"), text(3), tool(4, "a"), tool(5, "b"), tool(6, "c"), text(7)]);
    expect(b.map((x) => x.kind)).toEqual(["item", "item", "item", "tools", "item"]);
    const g = b[3];
    expect(g?.kind === "tools" && g.tools.map((t) => t.id)).toEqual([4, 5, 6]);
    expect(g?.kind === "tools" && g.id).toBe(4);
  });
  it("handles runs at the edges and empty input", () => {
    expect(groupItems([])).toEqual([]);
    expect(groupItems([tool(1, "a"), tool(2, "a")]).map((x) => x.kind)).toEqual(["tools"]);
  });
});

describe("plan card", () => {
  it("keeps todo_list out of tool groups and breaks the run", () => {
    const b = groupItems([tool(1, "a"), tool(2, "todo_list"), tool(3, "b"), tool(4, "c")]);
    expect(b.map((x) => x.kind)).toEqual(["item", "item", "tools"]);
    expect(b[1]?.kind === "item" && b[1].item.id).toBe(2);
  });
});

describe("summary", () => {
  const tools = [tool(1, "read_file", "ok", 0.5), tool(2, "read_file", "ok", 1.25), tool(3, "bash", "error", 2.5), tool(4, "grep", "ok", 0.05), tool(5, "edit", "ok", 0.1)];
  it("counts, sums, and lists the most frequent names", () => {
    const s = summarize(tools);
    expect(s).toMatchObject({ count: 5, failed: 1, running: null });
    expect(s.seconds).toBeCloseTo(4.4);
    expect(s.names).toBe("read_file ×2, bash, edit, +1");
  });
  it("writes the line, with failures and running state", () => {
    expect(summaryLine(summarize(tools))).toBe("5 outils · 4,4 s · 1 échec");
    expect(summaryLine(summarize([tool(1, "a", "ok", 1), tool(2, "b", "running")]))).toBe("2 outils · en cours");
    expect(summaryLine(summarize([tool(1, "a", "error", 1), tool(2, "b", "error", 1)]))).toBe("2 outils · 2,0 s · 2 échecs");
  });
});
