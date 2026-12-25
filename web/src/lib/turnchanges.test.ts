import { describe, expect, it } from "vitest";
import { changedBy, changesLine, countDiff, toolPaths } from "./turnchanges";

const git = (paths: string[], added = 0, removed = 0) => ({ files: paths.map((path) => ({ path })), added, removed });

describe("toolPaths", () => {
  it("keeps the paths of writing tools only, without duplicates", () => {
    const p = toolPaths([
      { name: "read_file", args: { path: "a.rs" } },
      { name: "write_file", args: { path: "src/b.rs", content: "x" } },
      { name: "edit_file", args: { file_path: "src/b.rs" } },
      { name: "apply_patch", args: { paths: ["c.md", "d.md"] } },
      { name: "grep", args: { path: "src" } },
      { name: "bash", args: { command: "ls" } },
    ]);
    expect(p).toEqual(["src/b.rs", "c.md", "d.md"]);
  });
  it("tolerates odd arguments", () => {
    expect(toolPaths([{ name: "write_file" }, { name: "write_file", args: "x" }, { name: "write_file", args: { path: 4 } }])).toEqual([]);
  });
});

describe("changedBy", () => {
  it("lists new git files and counts the difference of totals", () => {
    const c = changedBy(git(["old.rs"], 10, 2), git(["old.rs", "new.rs"], 25, 4), []);
    expect(c).toEqual({ files: ["new.rs"], added: 15, removed: 2, git: true });
  });
  it("adds files the tools wrote even if git already listed them", () => {
    const c = changedBy(git(["a.rs"], 1, 1), git(["a.rs"], 6, 1), ["src/a.rs"]);
    expect(c?.files).toEqual(["a.rs"]);
    expect(c?.added).toBe(5);
  });
  it("falls back to the tools without git", () => {
    expect(changedBy(null, null, ["a.rs"])).toEqual({ files: ["a.rs"], added: null, removed: null, git: false });
    expect(changedBy(null, null, [])).toBeNull();
  });
  it("says nothing when nothing changed", () => {
    expect(changedBy(git(["a"], 1, 1), git(["a"], 1, 1), [])).toBeNull();
  });
  it("has unknown totals when the starting state is unknown", () => {
    expect(changedBy(null, git(["a"], 9, 9), [])).toMatchObject({ files: ["a"], added: null, removed: null });
  });
});

describe("countDiff and changesLine", () => {
  it("counts +/- lines but not headers", () => {
    expect(countDiff("--- a\n+++ b\n@@\n-x\n+y\n+z\n ctx")).toEqual({ added: 2, removed: 1 });
  });
  it("words the line", () => {
    expect(changesLine({ files: ["a"], added: 2, removed: 1, git: true })).toBe("1 fichier modifié · +2 −1");
    expect(changesLine({ files: ["a", "b"], added: null, removed: null, git: false })).toBe("2 fichiers modifiés");
    expect(changesLine({ files: ["a"], added: 0, removed: 0, git: true })).toBe("1 fichier modifié");
  });
});

describe("refused writes", () => {
  it("do not count as changed files", () => {
    const w = { name: "write_file", args: { path: "a.md" } };
    expect(toolPaths([{ ...w, status: "error" }])).toEqual([]);
    expect(toolPaths([{ ...w, status: "ok" }])).toEqual(["a.md"]);
  });
});
