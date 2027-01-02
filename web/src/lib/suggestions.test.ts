import { describe, expect, it } from "vitest";
import { CODE, GENERIC, buildSuggestions, pickTask } from "./suggestions";

describe("buildSuggestions", () => {
  it("falls back to the generic ones", () => {
    expect(buildSuggestions({})).toEqual(GENERIC);
  });
  it("offers the code ones in a repository only", () => {
    expect(buildSuggestions({ git: { changed: 0 } })).toEqual(CODE);
  });
  it("shows the examples of the agent in place of the generic ones", () => {
    const examples = ["Prépare la paie", "Résume la convention", "c", "d"];
    const s = buildSuggestions({ examples, git: { changed: 2 }, recent: { id: "s1", title: "Hier", messages: 3 } });
    expect(s.map((x) => x.id)).toEqual(["recent", "ex-0", "ex-1", "ex-2", "ex-3"]);
    expect(s[1]).toMatchObject({ kind: "draft", text: "Prépare la paie" });
  });
  it("puts the context first and keeps at most four", () => {
    const s = buildSuggestions({ recent: { id: "s1", title: "Migrer la base", messages: 6 }, git: { changed: 3 }, task: { title: "Corriger le CI", status: "blocked" } });
    expect(s).toHaveLength(4);
    expect(s.map((x) => x.id).slice(0, 3)).toEqual(["recent", "git-changes", "task"]);
    expect(s[0]).toMatchObject({ kind: "resume", sessionId: "s1" });
    expect(s[1]?.label).toBe("Résume les 3 fichiers modifiés");
    expect(s[2]?.label).toBe("Débloque «\u00a0Corriger le CI\u00a0»");
  });
  it("does not repeat a generic git suggestion next to a real one", () => {
    const s = buildSuggestions({ git: { changed: 1 } });
    expect(s.some((x) => x.id === "g-git")).toBe(false);
    expect(s[0]?.label).toBe("Résume le fichier modifié");
  });
  it("ignores empty or untitled history and unknown task states", () => {
    expect(buildSuggestions({ recent: { id: "s", title: "  ", messages: 2 } })).toEqual(GENERIC);
    expect(buildSuggestions({ recent: { id: "s", title: "x", messages: 0 } })).toEqual(GENERIC);
    expect(buildSuggestions({ task: { title: "t", status: "done" } })).toEqual(GENERIC);
  });
  it("suggests publishing when commits are ahead and nothing is modified", () => {
    expect(buildSuggestions({ git: { changed: 0, ahead: 2 } })[0]?.label).toBe("Prépare la publication (2 commits en avance)");
  });
  it("shortens long titles", () => {
    const s = buildSuggestions({ recent: { id: "s", title: "x".repeat(80), messages: 1 } });
    expect(s[0]?.label.length).toBeLessThan(60);
    expect(s[0]?.label.endsWith("…")).toBe(true);
  });
});

describe("pickTask", () => {
  it("never offers a colleague's task", () => {
    const tasks = [
      { title: "Theirs", status: "blocked", owner: "bob@x", mine: false },
      { title: "Team", status: "blocked", owner: null, mine: false },
    ];
    expect(pickTask([{ name: "blocked", tasks }])?.title).toBe("Team");
  });
  const cols = [
    { name: "ready", tasks: [{ title: "R", status: "ready" }] },
    { name: "running", tasks: [{ title: "Run", status: "running" }] },
    { name: "blocked", tasks: [] },
  ];
  it("prefers blocked, then running, then ready", () => {
    expect(pickTask(cols)).toEqual({ title: "Run", status: "running" });
    expect(pickTask([cols[0]!])).toEqual({ title: "R", status: "ready" });
    expect(pickTask([])).toBeNull();
  });
});
