import { describe, expect, it } from "vitest";
import { diffColors } from "./diffColors";
import { patchResult } from "./patchResult";

const out = "patched src/a.ts: 1 replacement\n--- src/a.ts (checkpoint)\n+++ src/a.ts (current)\n@@ -1,2 +1,2 @@\n-const a = 1;\n+const a = 2;\n b\n";

describe("patchResult", () => {
  it("splits the message from the diff", () => {
    const r = patchResult(out)!;
    expect(r.message).toBe("patched src/a.ts: 1 replacement");
    expect(r.diff.startsWith("--- src/a.ts")).toBe(true);
    expect(diffColors(r.diff.split("\n"))[3]).toContain("hljs");
  });
  it("leaves any other result as it is", () => {
    expect(patchResult("error: old_string not found")).toBeNull();
  });
});
