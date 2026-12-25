import { describe, expect, it } from "vitest";
import type { CodeInfo } from "./code";
import { surfaceMove, surfaceOf } from "./surface";

const code = { repo: "a/b" } as CodeInfo;
const chat = { storedId: "s1", opening: null, code: null };
const coding = { storedId: "s2", opening: null, code };

describe("the two screens of a conversation", () => {
  it("reads the address", () => {
    expect(surfaceOf("/")).toBe("chat");
    expect(surfaceOf("/code")).toBe("code");
    expect(surfaceOf("/code/")).toBe("code");
    expect(surfaceOf("/files/")).toBeNull();
  });

  it("keeps a conversation on its own screen", () => {
    expect(surfaceMove("chat", chat, true, false)).toBe("stay");
    expect(surfaceMove("code", coding, false, true)).toBe("stay");
  });

  it("puts aside what was left open on the other screen", () => {
    expect(surfaceMove("chat", coding, true, false)).toBe("swap");
    expect(surfaceMove("code", chat, true, false)).toBe("swap");
  });

  it("follows a conversation opened on purpose", () => {
    expect(surfaceMove("chat", coding, true, true)).toBe("go");
    expect(surfaceMove("code", chat, false, true)).toBe("go");
  });

  it("waits until it knows what the conversation is", () => {
    expect(surfaceMove("chat", { storedId: "s", opening: null, code: undefined }, true, false)).toBe("stay");
    expect(surfaceMove("code", { ...chat, opening: { storedId: "s2", title: "" } }, true, false)).toBe("stay");
    expect(surfaceMove("code", { storedId: null, opening: null, code: undefined }, true, false)).toBe("stay");
  });
});
