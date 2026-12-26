import { describe, expect, it } from "vitest";
import { sandboxDoc, SANDBOX_CSP } from "./artifacts";
import { LIVE_PRELUDE, liveMessage, nextLook, type Live } from "./artifactLive";

const live = (o: Partial<Live> = {}): Live => ({ every_s: 900, fresh_at: 1000, tried_at: 1000, data: { a: 1 }, errors: {}, sources: [], ...o });

describe("living artifacts", () => {
  it("gives a page its empty figures after the policy and before its own code", () => {
    const doc = sandboxDoc("<!doctype html><script>render(window.neo.data)</script>", "html");
    expect(doc.indexOf(SANDBOX_CSP)).toBeLessThan(doc.indexOf(LIVE_PRELUDE));
    expect(doc.indexOf(LIVE_PRELUDE)).toBeLessThan(doc.indexOf("render("));
    expect(sandboxDoc("<svg/>", "svg")).not.toContain("window.neo");
  });
  it("sends the figures and their age", () => {
    expect(liveMessage(live())).toEqual({ type: "neo:data", data: { a: 1 }, errors: {}, at: 1000 });
  });
  it("asks again when the figures get old, neither at once nor in a day", () => {
    expect(nextLook(live(), 1000)).toBe(901_000);
    expect(nextLook(live(), 5000)).toBe(30_000);
    expect(nextLook(live({ every_s: 86_400 }), 1000)).toBe(3_600_000);
  });
});
