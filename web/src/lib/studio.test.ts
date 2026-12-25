import { describe, expect, it, vi } from "vitest";
import { DrawioBridge, ExcalidrawBridge, drawioUrl, parseDrawioMessage, parseHostMessage, pngOfExport, MAX_MESSAGE } from "./studio";

const j = (o: object) => JSON.stringify(o);

describe("parseDrawioMessage", () => {
  it("accepts only the known events, well formed", () => {
    expect(parseDrawioMessage(j({ event: "init" }))).toEqual({ event: "init" });
    expect(parseDrawioMessage(j({ event: "autosave", xml: "<mxfile/>", extra: 1 }))).toEqual({ event: "autosave", xml: "<mxfile/>" });
    expect(parseDrawioMessage(j({ event: "autosave" }))).toBeNull();
    expect(parseDrawioMessage(j({ event: "export", format: "png", data: "data:image/png;base64,AAAA" }))).toEqual({ event: "export", format: "png", data: "data:image/png;base64,AAAA" });
    expect(parseDrawioMessage(j({ event: "evil", xml: "x" }))).toBeNull();
  });
  it("refuses what is not a small JSON string", () => {
    expect(parseDrawioMessage({ event: "init" })).toBeNull();
    expect(parseDrawioMessage("not json")).toBeNull();
    expect(parseDrawioMessage("null")).toBeNull();
    expect(parseDrawioMessage("x".repeat(MAX_MESSAGE + 1))).toBeNull();
  });
});

describe("pngOfExport", () => {
  it("keeps the base64 of a PNG data URL only", () => {
    expect(pngOfExport("data:image/png;base64,iVBORw0=")).toBe("iVBORw0=");
    expect(pngOfExport("data:image/svg+xml;base64,AAAA")).toBeNull();
    expect(pngOfExport("data:image/png;base64,<script>")).toBeNull();
    expect(pngOfExport("data:image/png;base64," + "A".repeat(800 * 1024))).toBeNull();
  });
});

describe("drawioUrl", () => {
  it("is offline, embedded, JSON and follows the theme", () => {
    const u = new URL(drawioUrl("http://h", { lang: "fr", dark: true, mobile: true }));
    expect(u.pathname).toBe("/studio/drawio/index.html");
    const p = u.searchParams;
    expect([p.get("embed"), p.get("proto"), p.get("offline"), p.get("stealth")]).toEqual(["1", "json", "1", "1"]);
    expect([p.get("dark"), p.get("ui"), p.get("lang")]).toEqual(["1", "min", "fr"]);
    expect(new URL(drawioUrl("", { lang: "en", dark: false, mobile: false }), "http://h").searchParams.get("ui")).toBe("atlas");
  });
});

describe("DrawioBridge", () => {
  const setup = (xml = "<mxfile/>") => {
    const post = vi.fn();
    const change = vi.fn();
    const ready = vi.fn();
    return { b: new DrawioBridge(xml, post, change, ready), post, change, ready };
  };
  it("loads the diagram on init and reports changes after load only", () => {
    const { b, post, change, ready } = setup("<mxfile>a</mxfile>");
    b.receive(j({ event: "autosave", xml: "<mxfile>early</mxfile>" }));
    expect(change).not.toHaveBeenCalled();
    b.receive(j({ event: "init" }));
    expect(post).toHaveBeenCalledWith({ action: "load", xml: "<mxfile>a</mxfile>", autosave: 1 });
    b.receive(j({ event: "load" }));
    b.receive(j({ event: "load" }));
    expect(ready).toHaveBeenCalledTimes(1);
    b.receive(j({ event: "autosave", xml: "<mxfile>b</mxfile>" }));
    b.receive(j({ event: "autosave", xml: "<mxfile>b</mxfile>" }));
    expect(change).toHaveBeenCalledTimes(1);
    expect(b.current).toBe("<mxfile>b</mxfile>");
    b.receive("garbage");
    b.receive(j({ event: "unknown" }));
    expect(change).toHaveBeenCalledTimes(1);
  });
  it("exports a PNG preview, or null on timeout or when not ready", async () => {
    vi.useFakeTimers();
    const { b, post } = setup();
    expect(await b.exportPng()).toBeNull();
    b.receive(j({ event: "load" }));
    const p = b.exportPng();
    expect(post).toHaveBeenCalledWith({ action: "export", format: "png", scale: 1, border: 10 });
    b.receive(j({ event: "export", format: "png", data: "data:image/png;base64,QUJD" }));
    expect(await p).toBe("QUJD");
    const late = b.exportPng(1000);
    vi.advanceTimersByTime(1001);
    expect(await late).toBeNull();
    vi.useRealTimers();
  });
});

describe("parseHostMessage", () => {
  it("accepts the known events and refuses the rest", () => {
    expect(parseHostMessage(JSON.stringify({ event: "ready" }))).toEqual({ event: "ready" });
    expect(parseHostMessage(JSON.stringify({ event: "change", scene: "{}" }))).toEqual({ event: "change", scene: "{}" });
    expect(parseHostMessage(JSON.stringify({ event: "rendered", id: 3 }))).toEqual({ event: "rendered", id: 3 });
    expect(parseHostMessage(JSON.stringify({ event: "error", id: 2, message: "bad" }))).toEqual({ event: "error", id: 2, message: "bad" });
    expect(parseHostMessage(JSON.stringify({ event: "change" }))).toBeNull();
    expect(parseHostMessage(JSON.stringify({ event: "rendered", id: "x" }))).toBeNull();
    expect(parseHostMessage(JSON.stringify({ event: "other" }))).toBeNull();
    expect(parseHostMessage("not json")).toBeNull();
    expect(parseHostMessage({ event: "ready" })).toBeNull();
    expect(parseHostMessage("x".repeat(MAX_MESSAGE + 1))).toBeNull();
  });
});

describe("ExcalidrawBridge", () => {
  const msg = (o: object) => JSON.stringify(o);
  const make = () => {
    const sent: object[] = [];
    const changes: string[] = [];
    const b = new ExcalidrawBridge('{"a":1}', { dark: true, lang: "fr" }, (m) => sent.push(m), (s) => changes.push(s));
    return { b, sent, changes };
  };
  it("loads the scene once the page is ready, then reports real changes only", () => {
    const { b, sent, changes } = make();
    b.receive(msg({ event: "change", scene: '{"early":1}' }));
    expect(changes).toEqual([]);
    b.receive(msg({ event: "ready" }));
    b.receive(msg({ event: "ready" }));
    expect(sent).toEqual([{ action: "load", scene: '{"a":1}', dark: true, lang: "fr" }]);
    b.receive(msg({ event: "change", scene: '{"a":1}' }));
    expect(changes).toEqual([]);
    b.receive(msg({ event: "change", scene: '{"a":2}' }));
    expect(changes).toEqual(['{"a":2}']);
    expect(b.current).toBe('{"a":2}');
  });
  it("exports a PNG, or nothing when the page does not answer", async () => {
    const { b, sent } = make();
    expect(await b.exportPng()).toBeNull();
    b.receive(msg({ event: "ready" }));
    const p = b.exportPng(1000);
    expect(sent.at(-1)).toEqual({ action: "export" });
    b.receive(msg({ event: "export", data: "data:image/png;base64,AAAA" }));
    expect(await p).toBe("AAAA");
    expect(await b.exportPng(10)).toBeNull();
  });
});

describe("aperçu d'un diagramme sans Studio ouvert", () => {
  const msg = (o: object) => JSON.stringify(o);
  it("sait quand la scène Excalidraw est affichée, une seule fois", () => {
    let loaded = 0;
    const b = new ExcalidrawBridge("{}", { dark: false, lang: "fr" }, () => {}, () => {}, () => loaded++);
    b.receive(msg({ event: "loaded" }));
    expect(loaded).toBe(0); // pas avant que la page soit prête
    b.receive(msg({ event: "ready" }));
    b.receive(msg({ event: "loaded" }));
    b.receive(msg({ event: "loaded" }));
    expect(loaded).toBe(1);
  });
});
