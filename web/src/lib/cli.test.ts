import { describe, expect, it } from "vitest";
import { approvalChoice, clarifyAnswer, matchSessionId, parseInput } from "./cli";
import type { ApprovalCard, ClarifyCard } from "./conversation";

const card = (choices: string[]): ApprovalCard => ({
  kind: "approval",
  id: "srq-1",
  command: "rm -rf build",
  description: "delete",
  choices,
});

describe("parseInput", () => {
  it("tells commands, messages and blanks apart", () => {
    expect(parseInput("   ")).toEqual({ kind: "empty" });
    expect(parseInput("bonjour")).toEqual({ kind: "message", text: "bonjour" });
    expect(parseInput("/title Mon sujet")).toEqual({ kind: "command", name: "title", args: "Mon sujet" });
    expect(parseInput("/exit")).toEqual({ kind: "command", name: "quit", args: "" });
    expect(parseInput("/Q")).toEqual({ kind: "command", name: "quit", args: "" });
  });
  it("treats a path as a message", () => {
    expect(parseInput("/etc/hosts")).toEqual({ kind: "message", text: "/etc/hosts" });
  });
  it("keeps a skill command intact for the server", () => {
    expect(parseInput("/mon-skill fais ceci")).toEqual({ kind: "command", name: "mon-skill", args: "fais ceci" });
  });
});

describe("approvalChoice", () => {
  it("accepts only what the card offers; anything else denies", () => {
    const full = card(["once", "session", "always", "deny"]);
    expect(approvalChoice(full, "o")).toBe("once");
    expect(approvalChoice(full, "S")).toBe("session");
    expect(approvalChoice(full, "always")).toBe("always");
    expect(approvalChoice(full, "")).toBe("deny");
    // Comme la CLI (« y », « yes ») et en français.
    expect(approvalChoice(full, "yes")).toBe("once");
    expect(approvalChoice(full, "oui")).toBe("once");
    expect(approvalChoice(full, "ouais")).toBe("deny");
    const narrow = card(["once", "deny"]);
    expect(approvalChoice(narrow, "a")).toBe("deny");
    expect(approvalChoice(narrow, "s")).toBe("deny");
  });
});

describe("clarifyAnswer", () => {
  const c: ClarifyCard = {
    kind: "clarify",
    id: "srq-2",
    questions: [{ qid: "q0", question: "?", choices: ["blue", "red"], multi: false }],
  };
  it("maps a number to its choice and keeps free text", () => {
    expect(clarifyAnswer(c, 0, "2")).toBe("red");
    expect(clarifyAnswer(c, 0, "3")).toBe("3");
    expect(clarifyAnswer(c, 0, " vert ")).toBe("vert");
  });
});

describe("matchSessionId", () => {
  const ids = ["20261111_164358_88d36c", "20261111_164354_15fdd4", "20261112_090000_abcdef"];
  it("needs a unique prefix", () => {
    expect(matchSessionId(ids, "20261112")).toBe("20261112_090000_abcdef");
    expect(matchSessionId(ids, "20261111")).toBeNull();
    expect(matchSessionId(ids, "")).toBeNull();
    expect(matchSessionId(ids, ids[0] ?? "")).toBe(ids[0]);
  });
});
