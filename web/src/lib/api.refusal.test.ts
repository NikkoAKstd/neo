import { describe, expect, it } from "vitest";
import { refusalText } from "./api";

describe("refusalText", () => {
  it("names the account to allow, or the address to use", () => {
    expect(refusalText({ detail: "login not allowed", login: "a@example.org" })).toContain("a@example.org");
    expect(refusalText({ detail: "missing identity" })).toContain("tailscale serve");
    expect(refusalText(null)).toContain("Accès refusé");
  });
});
