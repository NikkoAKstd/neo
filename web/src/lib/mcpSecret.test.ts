import { describe, expect, it } from "vitest";
import { secretVarFor } from "./mcpSecret";

describe("secretVarFor", () => {
  it("keeps the name the user gave", () => {
    expect(secretVarFor("gmail", " GMAIL_CLIENT_SECRET ", "s3")).toBe("GMAIL_CLIENT_SECRET");
  });
  it("derives a valid name from the server when a secret is typed without one", () => {
    expect(secretVarFor("google-drive.v2", "", "s3")).toBe("MCP_GOOGLE_DRIVE_V2_CLIENT_SECRET");
  });
  it("declares nothing without a name or a secret", () => {
    expect(secretVarFor("gmail", "", "  ")).toBeNull();
  });
});
