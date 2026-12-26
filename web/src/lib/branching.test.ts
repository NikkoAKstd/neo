import { describe, expect, it } from "vitest";
import { branchCount, branchNotes } from "./branching";
import { Conversation } from "./conversation";
import type { Gateway } from "./gateway";

const rows = [
  { role: "system", content: "règles" },
  { role: "user", content: "q1" },
  { role: "assistant", content: "", },
  { role: "tool", content: "out" },
  { role: "assistant", content: "réponse 1" },
  { role: "user", content: "q2" },
  { role: "assistant", content: "réponse 2" },
];

describe("branchCount", () => {
  it("counts the non-system messages up to and including the answer", () => {
    expect(branchCount(rows, 0, "réponse 1")).toBe(4);
    expect(branchCount(rows, 1, "réponse 2")).toBe(6);
  });
  it("ignores empty tool-call messages when ranking answers", () => {
    expect(branchCount(rows, 0, "réponse 1")).toBe(4);
  });
  it("refuses when the text differs or the answer does not exist", () => {
    expect(branchCount(rows, 0, "autre chose")).toBeNull();
    expect(branchCount(rows, 2, "x")).toBeNull();
  });
  it("tolerates surrounding whitespace", () => {
    expect(branchCount(rows, 1, "  réponse 2\n")).toBe(6);
  });
});

describe("branchNotes", () => {
  it("says nothing when the copy has exactly its files, or when there are none", () => {
    expect(branchNotes({ status: "forked", uncertain_total: 0, skipped_total: 0, truncated: false, host_folder: false })).toEqual([]);
    expect(branchNotes({ status: "not_forked", reason: "the tools are off", same_files: false })).toEqual([]);
    expect(branchNotes(null)).toEqual([]);
  });
  it("says that both conversations share their files when nothing was copied", () => {
    const [n, ...rest] = branchNotes({ status: "not_forked", reason: "workspace quota exceeded", same_files: true });
    expect(n).toContain("workspace quota exceeded");
    expect(rest).toEqual([]);
  });
  it("names what is not as it was, three files at most", () => {
    const notes = branchNotes({ status: "forked", host_folder: true, uncertain: ["a", "b", "c", "d"], uncertain_total: 9, skipped: ["big.bin"], skipped_total: 1, truncated: true });
    expect(notes).toHaveLength(4);
    expect(notes[1]).toContain("9");
    expect(notes[1]).toContain("a, b, c…");
    expect(notes[2]).toMatch(/big\.bin$/);
  });
});

describe("Conversation.branch", () => {
  const fake = (during?: (c: Conversation) => void) => {
    const calls: Array<{ method: string; params: Record<string, unknown> }> = [];
    let conv: Conversation;
    const gw = {
      connection: "open",
      call: async (method: string, params: Record<string, unknown>) => {
        calls.push({ method, params });
        if (method === "session.create") return { session_id: "live1", stored_session_id: "st1", info: {} };
        if (method === "session.branch") {
          during?.(conv);
          return { stored_session_id: "st2", title: "Copie", workspace: { status: "not_forked", reason: "quota", same_files: true } };
        }
        if (method === "session.resume") return { session_id: "live2", stored_session_id: params.session_id, messages: [], info: {} };
        return {};
      },
    } as unknown as Gateway;
    conv = new Conversation(gw);
    return { calls, conv };
  };
  it("asks for the files too, opens the copy and says what could not be copied", async () => {
    const { calls, conv } = fake();
    await conv.ensure();
    expect(await conv.branch()).toBe("st2");
    expect(calls.find((c) => c.method === "session.branch")?.params).toEqual({ session_id: "live1", workspace: true });
    expect(conv.getState().storedId).toBe("st2");
    expect(conv.getState().items.filter((i) => i.kind === "note").map((i) => "text" in i && i.text).join()).toContain("quota");
  });
  it("does not leave a conversation opened during the copy", async () => {
    const { calls, conv } = fake((c) => c.reset());
    await conv.ensure();
    await conv.branch();
    expect(calls.some((c) => c.method === "session.resume")).toBe(false);
    expect(conv.getState().storedId).toBeNull();
  });
});
