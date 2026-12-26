import { describe, expect, it } from "vitest";
import { desksOf, doing, officeSummary, workFromRows } from "./office";

const rows = [
  { session_key: "a", title: "Audit", status: "running", profile: "dev", tool: "shell_exec", started_at: 10, helpers: 2 },
  { session_key: "b", title: "Site", status: "waiting", waiting_for: "approval", profile: "dev", started_at: 20 },
  { session_key: "c", title: "Veille", status: "running", started_at: 5 },
];
const agents = [{ name: "default" }, { name: "dev", display_name: "Développeur" }, { name: "note" }];
const plain = (s: string) => s.replace(/\s/g, " ");

describe("the office", () => {
  it("seats each agent with what it does, what waits first", () => {
    const desks = desksOf(agents, workFromRows(rows));
    expect(desks.map((d) => [d.label, d.mood, d.works.map((w) => w.id), d.helpers])).toEqual([
      ["default", "working", ["c"], 0],
      ["Développeur", "waiting", ["b", "a"], 2],
      ["note", "idle", [], 0],
    ]);
    expect(plain(officeSummary(desks))).toBe("1 agent vous attend · 1 agent branché · 1 agent débranché");
  });
  it("keeps a seat for an agent that is not listed while it works", () => {
    expect(desksOf([{ name: "default" }], workFromRows(rows)).map((d) => d.name)).toEqual(["default", "dev"]);
    expect(desksOf(agents, workFromRows(null)).every((d) => d.mood === "idle")).toBe(true);
  });
  it("says what an agent does in plain words", () => {
    const [a, b, c] = workFromRows(rows);
    expect([a!, b!, c!].map(doing)).toEqual(["lance une commande", "attend votre accord", "réfléchit"]);
    expect(doing({ ...b!, question: true })).toBe("a une question");
    expect(doing({ ...a!, tool: "mcp__github__get_issue" })).toBe("utilise github · get_issue");
  });
});
