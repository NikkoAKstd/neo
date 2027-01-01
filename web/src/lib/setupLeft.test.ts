import { describe, expect, it } from "vitest";
import { setupLeft } from "./setupLeft";

const slack = (open: boolean, accounts = 0) => ({
  platforms: [{ name: "slack", open, connected: true }],
  accounts: Array.from({ length: accounts }, (_, i) => ({ id: `${i}`, platform: "slack", name: "n", account: "a" })),
  waiting: [],
});

describe("what a person still has to set up", () => {
  it("lists the services not connected and a chat account not linked", () => {
    const out = setupLeft([{ name: "gitlab", connected: false }, { name: "jira", connected: true }], slack(true));
    expect(out).toHaveLength(2);
    expect(out[0]).toContain("gitlab");
  });

  it("says nothing when there is nothing to do", () => {
    expect(setupLeft([], null)).toEqual([]);
    expect(setupLeft([], slack(false))).toEqual([]);
    expect(setupLeft([], slack(true, 1))).toEqual([]);
  });
});
