import { describe, expect, it } from "vitest";
import { extensionOf, fileName, parseToolResult, pendingOf, sandboxDoc, SANDBOX_CSP } from "./artifacts";

describe("artifacts", () => {
  it("puts the no-network policy before anything the page holds", () => {
    const doc = sandboxDoc("<!DOCTYPE html><script>fetch('https://x')</script><html><head><title>t</title></head></html>", "html");
    expect(doc.startsWith(`<!doctype html><meta http-equiv="Content-Security-Policy" content="${SANDBOX_CSP}">`)).toBe(true);
    expect(doc.indexOf("Content-Security-Policy")).toBeLessThan(doc.indexOf("<script>"));
    expect(doc.match(/<!doctype/gi)?.length).toBe(1);
    expect(sandboxDoc("<p>hi</p>", "html")).toContain("<p>hi</p>");
    expect(sandboxDoc("<svg/>", "svg")).toContain("<body><svg/></body>");
    expect(SANDBOX_CSP).toContain("connect-src 'none'");
    expect(SANDBOX_CSP).not.toContain("http");
  });

  it("names downloads from the title and kind", () => {
    expect(fileName({ title: "Rapport d'été 2026", kind: "markdown", language: "" })).toBe("rapport-d-ete-2026.md");
    expect(fileName({ title: "///", kind: "html", language: "" })).toBe("artefact.html");
    expect(extensionOf({ kind: "code", language: "Rust" })).toBe("rs");
    expect(extensionOf({ kind: "code", language: "zig" })).toBe("zig");
    expect(extensionOf({ kind: "code", language: "../x" })).toBe("txt");
  });

  it("reads the tool result in its two shapes", () => {
    const out = { ok: true, action: "create", artifact: { id: "art_1", title: "T", kind: "svg", language: "", version: 2, size: 9 } };
    expect(parseToolResult({ output: JSON.stringify(out), exit_code: 0 })?.artifact.version).toBe(2);
    expect(parseToolResult(JSON.stringify(out))?.action).toBe("create");
    expect(parseToolResult({ ...out, artifact: { ...out.artifact, kind: "exe" } })?.artifact.kind).toBe("text");
    expect(parseToolResult("not json")).toBeNull();
    expect(parseToolResult({ output: "", error: "boom" })).toBeNull();
    expect(pendingOf({ action: "create", title: "Plan" })).toEqual({ action: "create", title: "Plan", kind: "" });
    expect(pendingOf(null).title).toBe("");
  });
});
