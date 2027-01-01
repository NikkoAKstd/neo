import { describe, expect, it } from "vitest";
import { refusalText } from "./api";

describe("refusalText", () => {
  it("names the account to allow, or the address to use", () => {
    expect(refusalText({ detail: "login not allowed", login: "a@example.org" })).toContain("a@example.org");
    expect(refusalText({ detail: "missing identity" })).toContain("tailscale serve");
    expect(refusalText(null)).toContain("Accès refusé");
  });

  it("says whom to ask, without a word about the configuration", () => {
    const asked = refusalText({ detail: "login not allowed", login: "a@example.org", contact: "it@example.org" });
    expect(asked).toContain("it@example.org");
    const managed = refusalText({ detail: "login not allowed", login: "a@example.org", managed: true });
    expect(managed).toContain("a@example.org");
    for (const text of [asked, managed]) expect(text).not.toContain("config");
  });
});
