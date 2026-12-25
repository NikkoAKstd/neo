import { describe, expect, it } from "vitest";
import { Conversation, initialState, reduceEvent } from "./conversation";
import type { Gateway, GatewayEvent } from "./gateway";

type Call = { method: string; params: Record<string, unknown>; done: (r: unknown) => void; fail: (e: Error) => void };

/** Faux socket dont chaque réponse part quand le test le décide. */
function slow() {
  const calls: Call[] = [];
  let onRequest: (r: { id: string; method: string; params: Record<string, unknown> }) => void = () => undefined;
  let onEvent: (e: GatewayEvent) => void = () => undefined;
  const gw = {
    connection: "open",
    onState: () => () => undefined,
    onEvent: (cb: typeof onEvent) => ((onEvent = cb), () => undefined),
    onRequest: (cb: typeof onRequest) => ((onRequest = cb), () => undefined),
    call: (method: string, params: Record<string, unknown>) => new Promise((done, fail) => calls.push({ method, params, done, fail })),
  } as unknown as Gateway;
  const conv = new Conversation(gw);
  conv.attachShared();
  const last = (method: string) => [...calls].reverse().find((c) => c.method === method)!;
  return { calls, conv, last, request: (r: Parameters<typeof onRequest>[0]) => onRequest(r), event: (e: GatewayEvent) => onEvent(e) };
}
const tick = () => new Promise((r) => setTimeout(r, 0));
const opened = (id: string, extra = {}) => ({ session_id: `live-${id}`, messages: [], info: {}, ...extra });

describe("une conversation à la fois", () => {
  it("n'écrit pas le tour d'une autre session dans l'écran d'une nouvelle conversation", () => {
    const s = reduceEvent(initialState(), { type: "message.delta", session_id: "ailleurs", payload: { text: "bruit" } } as unknown as GatewayEvent);
    expect(s.items).toHaveLength(0);
    expect(s.running).toBe(false);
  });

  it("ne montre pas la carte d'une autre session sur l'écran d'une nouvelle conversation", () => {
    const { conv, request } = slow();
    request({ id: "srq-1", method: "approval", params: { session_id: "ailleurs", command: "ls", choices: ["once"] } });
    expect(conv.getState().cards).toHaveLength(0);
  });

  it("montre la dernière conversation demandée, même si la première répond après", async () => {
    const { conv, calls } = slow();
    const a = conv.resume("a", "A");
    expect(conv.getState().opening).toEqual({ storedId: "a", title: "A" });
    const b = conv.resume("b", "B");
    calls[1]!.done(opened("b"));
    expect(await b).toBe(true);
    calls[0]!.done(opened("a"));
    expect(await a).toBe(false);
    expect(conv.getState()).toMatchObject({ storedId: "b", title: "B", liveId: "live-b" });
    expect(conv.getState().opening ?? null).toBeNull();
  });

  it("garde l'écran courant quand l'ouverture échoue, et le dit à l'appelant", async () => {
    const { conv, calls } = slow();
    const a = conv.resume("a");
    calls[0]!.fail(new Error("session not found"));
    await expect(a).rejects.toThrow("session not found");
    expect(conv.getState().opening).toBeNull();
  });

  it("envoie le premier message dans la session ouverte pour lui, pas dans celle ouverte entre-temps", async () => {
    const { conv, last } = slow();
    const sent = conv.send("bonjour");
    const other = conv.resume("b", "B");
    last("session.resume").done(opened("b"));
    await other;
    last("session.create").done({ session_id: "live-new", stored_session_id: "new" });
    await tick();
    expect(last("prompt.submit").params).toEqual({ session_id: "live-new", text: "bonjour" });
    last("prompt.submit").done({});
    await sent;
    expect(conv.getState()).toMatchObject({ storedId: "b", running: false });
    expect(conv.getState().items).toHaveLength(0);
  });

  it("dit que la session vient de l'écran vide (le brouillon la suit), pas quand on en ouvre une autre", async () => {
    const { conv, last } = slow();
    const p = conv.ensure();
    last("session.create").done({ session_id: "l", stored_session_id: "s" });
    await p;
    expect(conv.getState().fromDraft).toBe(true);
    const r = conv.resume("b");
    last("session.resume").done(opened("b"));
    await r;
    expect(conv.getState().fromDraft).toBeFalsy();
  });

  it("refait un tour sans doubler le message, et s'arrête si une autre conversation est ouverte", async () => {
    const { conv, last, calls } = slow();
    const r = conv.resume("a");
    last("session.resume").done(opened("a"));
    await r;
    const redo = conv.redo("encore");
    const other = conv.resume("b");
    last("session.resume").done(opened("b"));
    await other;
    last("session.undo").done({ removed: 2 });
    await redo;
    expect(calls.some((c) => c.method === "prompt.submit")).toBe(false);
  });
});

describe("comparer des modèles", () => {
  const state = (status: "running" | "done") => ({ compare_id: "c1", question: "?", answers: [{ model: "a", text: status === "done" ? "8080" : "", status, error: null, seconds: 1, input_tokens: 1, output_tokens: 1, cost_usd: null }] });
  it("relit la conversation quand une réponse est gardée, et oublie la comparaison", async () => {
    const { conv, calls, last, event } = slow();
    const r = conv.resume("a", "A");
    calls[0]!.done(opened("a"));
    await r;
    const asked = conv.compareModels("?", ["a", "b"]);
    await tick();
    expect(last("compare.start").params).toEqual({ session_id: "live-a", text: "?", models: ["a", "b"] });
    last("compare.start").done(state("running"));
    await asked;
    event({ type: "compare.delta", session_id: "live-a", payload: { compare_id: "c1", index: 0, at: 0, text: "80" } } as unknown as GatewayEvent);
    expect(conv.getState().compare?.answers[0]!.text).toBe("80");
    event({ type: "compare.update", session_id: "live-a", payload: state("done") } as unknown as GatewayEvent);
    void conv.keepAnswer(0);
    expect(last("compare.keep").params).toEqual({ session_id: "live-a", compare_id: "c1", index: 0 });
    event({ type: "compare.kept", session_id: "live-a", payload: { compare_id: "c1", index: 0 } } as unknown as GatewayEvent);
    expect(conv.getState().compare).toBeNull();
    expect(last("session.resume").params).toMatchObject({ session_id: "a" });
    expect(calls.filter((c) => c.method === "session.resume")).toHaveLength(2);
  });
  it("retrouve une comparaison en attente en rouvrant la conversation, pas celle d'une autre", async () => {
    const { conv, calls, last } = slow();
    const a = conv.resume("a");
    calls[0]!.done(opened("a"));
    await a;
    const pending = last("compare.get");
    const b = conv.resume("b");
    last("session.resume").done(opened("b"));
    await b;
    pending.done({ compare: state("done") });
    await tick();
    expect(conv.getState().compare ?? null).toBeNull();
    last("compare.get").done({ compare: state("done") });
    await tick();
    expect(conv.getState().compare?.answers[0]!.text).toBe("8080");
  });
});
