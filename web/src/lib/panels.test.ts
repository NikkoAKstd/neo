import { describe, expect, it } from "vitest";
import { PANEL_CSP, PANEL_SANDBOX, answer, buildSrcdoc, parseMessage, readThemeTokens, sourceData, type PanelContext } from "./panels";

const ctx: PanelContext = {
  session: { model: "m", profile: "p", project: "", state: "idle", running: false, context_pct: 12, tokens_in: 1, tokens_out: 2, calls: 3 },
  theme: { variant: "dark", tokens: { accent: "#fff" } },
};

describe("panels", () => {
  it("le bac à sable n'autorise que les scripts", () => {
    expect(PANEL_SANDBOX).toBe("allow-scripts");
    expect(PANEL_SANDBOX).not.toContain("same-origin");
    expect(PANEL_CSP).toContain("connect-src 'none'");
  });
  it("la CSP précède le contenu et remplace le doctype", () => {
    const d = buildSrcdoc("<!DOCTYPE html><html><body>x</body></html>");
    expect(d.startsWith("<!doctype html><meta http-equiv=\"Content-Security-Policy\"")).toBe(true);
    expect(d.indexOf("Content-Security-Policy")).toBeLessThan(d.indexOf("<body>"));
    expect(d.match(/doctype/gi)).toHaveLength(1);
  });
  it("ne lit que le protocole", () => {
    expect(parseMessage({ type: "neo:request", id: 1, source: "session" })).not.toBeNull();
    expect(parseMessage({ type: "neo:subscribe", source: "theme" })).not.toBeNull();
    expect(parseMessage({ type: "x", source: "session" })).toBeNull();
    expect(parseMessage("neo:request")).toBeNull();
    expect(parseMessage({ type: "neo:request", id: {}, source: "session" })).toBeNull();
    expect(parseMessage({ type: "neo:request", id: 1, source: "x".repeat(65) })).toBeNull();
  });
  it("ne sert que les sources déclarées et connues", () => {
    expect(sourceData("session", ["session"], ctx)).toBe(ctx.session);
    expect(sourceData("theme", ["session"], ctx)).toBeUndefined();
    expect(sourceData("usage.summary", ["usage.summary"], ctx)).toBeUndefined();
    expect(answer({ id: 7, source: "theme" }, [], ctx)).toEqual({ type: "neo:response", id: 7, ok: false, error: "source not available" });
    expect(answer({ id: 7, source: "theme" }, ["theme"], ctx)).toMatchObject({ ok: true, id: 7 });
  });
  it("lit les jetons courants", () => {
    const s = { getPropertyValue: (k: string) => (k === "--accent" ? " #123 " : k === "--zzz" ? "x" : "") };
    expect(readThemeTokens(s)).toEqual({ accent: "#123" });
  });
});

describe("panels : schéma de couleurs", () => {
  it("aligne le color-scheme du cadre sur la page", () => {
    expect(buildSrcdoc("<p>x</p>", "light")).toContain('<meta name="color-scheme" content="light">');
    expect(buildSrcdoc("<p>x</p>")).toContain('content="dark"');
  });
});
