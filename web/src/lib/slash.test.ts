import { describe, expect, it } from "vitest";
import { catalogCommands, commandNameError, nativeCommands, parseSlash, parseSwitch, slashAt, slashCandidates } from "./slash";

describe("slashAt", () => {
  it("opens on a lone / at the start and follows the word", () => {
    expect(slashAt("/", 1)).toEqual({ query: "" });
    expect(slashAt("/com", 4)).toEqual({ query: "com" });
  });
  it("stays closed elsewhere", () => {
    expect(slashAt("bonjour /com", 12)).toBeNull();
    expect(slashAt("/compact now", 12)).toBeNull();
    expect(slashAt("/etc/hosts", 10)).toBeNull();
    expect(slashAt("", 0)).toBeNull();
  });
});

describe("slashCandidates", () => {
  const all = [...nativeCommands(), { name: "review", desc: "Revue de code", kind: "skill" as const }];
  it("lists everything for a bare /", () => {
    expect(slashCandidates("", all).length).toBe(all.length);
  });
  it("puts prefix matches first and accepts the description", () => {
    expect(slashCandidates("co", all)[0]?.name).toBe("compact");
    expect(slashCandidates("revue", all).map((c) => c.name)).toContain("review");
  });
});

describe("parseSlash", () => {
  it("reads a command and its argument", () => {
    expect(parseSlash("/Title Mon plan")).toEqual({ name: "title", arg: "Mon plan" });
    expect(parseSlash("  /compact ")).toEqual({ name: "compact", arg: "" });
  });
  it("leaves paths and sentences alone", () => {
    expect(parseSlash("/etc/hosts")).toBeNull();
    expect(parseSlash("hello /compact")).toBeNull();
  });
});

describe("custom commands", () => {
  it("are told from skills, with the arguments they expect", () => {
    expect(catalogCommands({ pairs: [["/deploy", "Ship"], ["/demo", "A skill"], ["/bare", "x"]], custom: { "/deploy": "<env>", "/bare": "" } })).toEqual([
      { name: "deploy", desc: "Ship", arg: "<env>", kind: "custom" },
      { name: "demo", desc: "A skill", arg: undefined, kind: "skill" },
      { name: "bare", desc: "x", arg: undefined, kind: "custom" },
    ]);
    expect(catalogCommands({})).toEqual([]);
  });
  it("come before the others of the same rank", () => {
    const mine = { name: "notes", desc: "", kind: "custom" as const };
    expect(slashCandidates("", [...nativeCommands(), mine])[0]).toEqual(mine);
    expect(slashCandidates("n", [...nativeCommands(), mine]).slice(0, 2).map((c) => c.name)).toEqual(["notes", "new"]);
    expect(slashCandidates("ne", [...nativeCommands(), mine])[0]!.name).toBe("new");
  });
  it("have a name the page can call", () => {
    expect(commandNameError("deploy-2", ["x"])).toBe("");
    for (const bad of ["", "Deploy", "2x", "a b", "a_b", "a".repeat(41), "plan", "x"]) expect(commandNameError(bad, ["x"]), bad).not.toBe("");
  });
});

describe("parseSwitch", () => {
  it("reads on/off", () => {
    expect(parseSwitch("on")).toBe(true);
    expect(parseSwitch("OFF")).toBe(false);
    expect(parseSwitch("")).toBeUndefined();
  });
});
