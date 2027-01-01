import { describe, expect, it } from "vitest";
import { cardOf, initialState, itemsFromRows, reduceEvent, unseenInflight, type ConvState } from "./conversation";
import type { GatewayEvent } from "./gateway";

const ev = (type: string, payload: Record<string, unknown> = {}, session_id = "s1"): GatewayEvent => ({
  type,
  session_id,
  payload,
});
const run = (events: GatewayEvent[], from?: Partial<ConvState>): ConvState =>
  events.reduce(reduceEvent, { ...initialState(), liveId: "s1", ...from });

describe("rate limit (429)", () => {
  it("shows the wait as the turn status", () => {
    const s = run([ev("status.update", { kind: "rate_limited", retry_in_s: 5, attempt: 1, max: 2 })]);
    expect(s.running).toBe(true);
    expect(s.status).toContain("429");
    expect(s.status).toContain("5 s");
  });

  it("tells the other failures it waits after", () => {
    const status = (reason: string) => run([ev("status.update", { kind: "rate_limited", reason, retry_in_s: 2, attempt: 1, max: 2 })]).status;
    expect(status("server_error")).toContain("Erreur du fournisseur");
    expect(status("network")).toContain("injoignable");
    expect(status("rate_limit")).toContain("429");
  });

  it("says that an answered card waits for a free slot, until it has one", () => {
    const waiting = ev("status.update", { kind: "waiting_slot", text: "x" });
    expect(run([waiting]).status).toMatch(/serveur est occupé|server is busy/);
    expect(run([waiting, ev("status.update", { kind: "slot_taken", text: "" })]).status).toBe("");
  });

  it("says how many messages are served first while a message waits", () => {
    const queued = (ahead: number) => run([ev("status.update", { kind: "queued", ahead, text: "x" })]).status;
    expect(queued(0)).toMatch(/prochain|next/);
    expect(queued(3)).toContain("3");
    expect(run([ev("status.update", { kind: "queued", ahead: 2, text: "x" }), ev("status.update", { kind: "slot_taken", text: "" })]).status).toBe("");
  });

  it("ignores the other status updates", () => {
    expect(run([ev("status.update", { kind: "compacting", text: "x" })]).status).toBe("");
  });

  it("tells a 429 error in plain French, with the delay when there is one", () => {
    const e = (message: string) => run([ev("error", { message })]).items[0];
    expect(e("the provider is rate limiting requests (HTTP 429): try again in 42 s")).toMatchObject({
      level: "error",
      text: expect.stringContaining("42 s"),
    });
    expect(e("the provider is rate limiting requests (HTTP 429)")).toMatchObject({
      text: expect.stringContaining("quelques instants"),
    });
    expect(e("something unknown")).toMatchObject({ text: "something unknown" });
  });
});

describe("reduceEvent", () => {
  it("streams a reply and lets the final text win", () => {
    const s = run([
      ev("message.start"),
      ev("message.delta", { text: "Hello " }),
      ev("message.delta", { text: "wor" }),
      ev("message.complete", { text: "Hello world", status: "complete", usage: { context_max: 1000, context_used: 10, context_percent: 1 } }),
    ]);
    expect(s.items).toHaveLength(1);
    expect(s.items[0]).toMatchObject({ kind: "assistant", text: "Hello world", streaming: false });
    expect(s.running).toBe(false);
    expect(s.usage).toEqual({ contextMax: 1000, contextUsed: 10, contextPercent: 1 });
  });

  it("opens a new assistant message after a tool call", () => {
    const s = run([
      ev("message.delta", { text: "Let me look." }),
      ev("tool.start", { tool_id: "t1", name: "shell_exec", context: "ls", args: { command: "ls" } }),
      ev("tool.complete", { tool_id: "t1", name: "shell_exec", duration_s: 0.2, result: { output: "a", exit_code: 0, error: null } }),
      ev("message.delta", { text: "Done." }),
      ev("message.complete", { text: "Done.", status: "complete" }),
    ]);
    expect(s.items.map((i) => i.kind)).toEqual(["assistant", "tool", "assistant"]);
    expect(s.items[1]).toMatchObject({ status: "ok", durationS: 0.2 });
    expect(s.items[2]).toMatchObject({ text: "Done.", streaming: false });
  });

  it("flags a failing tool", () => {
    const s = run([
      ev("tool.start", { tool_id: "t1", name: "shell_exec", context: "false" }),
      ev("tool.complete", { tool_id: "t1", result: { output: "", exit_code: 1, error: null } }),
      ev("tool.start", { tool_id: "t2", name: "read_file", context: "x" }),
      ev("tool.complete", { tool_id: "t2", result: { output: "", exit_code: -1, error: "denied" } }),
    ]);
    expect(s.items.map((i) => (i.kind === "tool" ? i.status : ""))).toEqual(["error", "error"]);
  });

  it("marks an interrupted turn and keeps the partial text", () => {
    const s = run([
      ev("message.delta", { text: "partial" }),
      ev("message.complete", { text: "partial", status: "interrupted" }),
    ]);
    expect(s.items[0]).toMatchObject({ text: "partial", interrupted: true });
    expect(s.running).toBe(false);
  });

  it("marks a reply cut at the output limit, live and read again", () => {
    const s = run([ev("message.delta", { text: "half" }), ev("message.complete", { text: "half", status: "complete", finish_reason: "length" })]);
    expect(s.items[0]).toMatchObject({ text: "half", cut: true, interrupted: false });
    const { items } = itemsFromRows([{ role: "assistant", text: "half", display_kind: "cut" }, { role: "assistant", text: "whole" }], 1);
    expect(items[0]).toMatchObject({ text: "half", cut: true });
    expect(items[1]).not.toHaveProperty("cut");
  });

  it("adds the final text when nothing streamed (resumed turn)", () => {
    const s = run([ev("message.complete", { text: "Hi", status: "complete" })]);
    expect(s.items).toHaveLength(1);
    expect(s.items[0]).toMatchObject({ kind: "assistant", text: "Hi" });
  });

  it("reports an error and stops the turn", () => {
    const s = run([ev("message.start"), ev("error", { message: "model failed" })]);
    expect(s.running).toBe(false);
    expect(s.items.at(-1)).toMatchObject({ kind: "note", level: "error", text: "model failed" });
  });

  it("ignores events of another session", () => {
    const s = run([ev("message.delta", { text: "x" }, "other")]);
    expect(s.items).toHaveLength(0);
  });

  it("tracks title, model and yolo from session events", () => {
    const s = run([
      ev("session.title", { title: "Hello" }),
      ev("session.info", { model: "m1", yolo: true }),
    ]);
    expect(s).toMatchObject({ title: "Hello", model: "m1", yolo: true });
  });

  it("drops a card cancelled by the server", () => {
    const card = cardOf({ id: "srq-1", method: "approval", params: { command: "rm x", choices: ["once", "deny"] } });
    const s = run([ev("request.cancel", { id: "srq-1", method: "approval", reason: "resolved" })], { cards: card ? [card] : [] });
    expect(s.cards).toHaveLength(0);
  });
});

describe("workspace info", () => {
  it("garde le nom du workspace et du projet, pas le dossier", () => {
    const s = reduceEvent(
      { ...initialState(), liveId: "s1" },
      ev("session.info", {
        cwd: "/workspace/abc123",
        project: { id: "p_1", name: "App" },
        workspace: { name: "App", kind: "project" },
      }),
    );
    expect(s.workspaceName).toBe("App");
    expect(s.workspaceKind).toBe("project");
    expect(s.project).toEqual({ id: "p_1", name: "App" });
  });
});

describe("cardOf", () => {
  it("reads an approval request", () => {
    expect(
      cardOf({
        id: "srq-9",
        method: "approval",
        params: { command: "chmod 777 x", description: "perms", request_id: "r1", choices: ["once", "deny"], timeout_s: 300 },
      }),
    ).toMatchObject({ kind: "approval", id: "srq-9", requestId: "r1", command: "chmod 777 x", timeoutS: 300 });
  });
  it("keeps the rule a card suggests, and only a whole one", () => {
    const card = (rule: unknown) => cardOf({ id: "srq-9", method: "approval", params: { command: "cargo test a", choices: ["once", "deny"], rule } });
    expect(card({ command: "cargo test …", times: 3 })).toMatchObject({ rule: { command: "cargo test …", times: 3 } });
    for (const bad of [undefined, "x", {}, { command: "cargo test …" }]) expect(card(bad)).not.toHaveProperty("rule");
  });
  it("reads a clarify request", () => {
    const c = cardOf({
      id: "srq-2",
      method: "clarify",
      params: { questions: [{ qid: "q0", question: "Colour?", choices: ["blue", "red"], multi_select: false }] },
    });
    expect(c).toMatchObject({ kind: "clarify", questions: [{ qid: "q0", choices: ["blue", "red"] }] });
  });
  it("reads the plan of plan mode as a clarify card carrying its Markdown", () => {
    const c = cardOf({
      id: "srq-3",
      method: "clarify",
      params: { questions: [{ qid: "plan_mode", question: "Plan to approve:\n\n## Goal\n- step", choices: ["approve", "keep planning"], multi_select: false }] },
    });
    expect(c).toMatchObject({ kind: "clarify", plan: "## Goal\n- step" });
  });
  it("ignores what it does not know", () => {
    expect(cardOf({ id: "x", method: "sudo", params: {} })).toBeNull();
  });
});

describe("itemsFromRows", () => {
  it("maps user, assistant and tool rows and skips hidden ones", () => {
    const { items, nextId } = itemsFromRows(
      [
        { role: "user", text: "hi" },
        { role: "user", text: "secret", display_kind: "hidden" },
        { role: "tool", name: "read_file", context: "a.txt", tool_call_id: "c1" },
        { role: "assistant", text: "done" },
      ],
      1,
    );
    expect(items.map((i) => i.kind)).toEqual(["user", "tool", "assistant"]);
    expect(nextId).toBe(4);
  });
});

describe("reopening a conversation", () => {
  it("keeps the tool results and says which ones failed", () => {
    const { items } = itemsFromRows(
      [
        { role: "tool", name: "shell_exec", result: { output: "boum", exit_code: 2 } },
        { role: "tool", name: "read_file", result: { error: "absent", exit_code: -1 } },
        { role: "tool", name: "read_file", result: { output: "ok", exit_code: 0 } },
        { role: "tool", name: "read_file" },
      ],
      1,
    );
    expect(items.map((i) => i.kind === "tool" && i.status)).toEqual(["error", "error", "ok", "ok"]);
    expect(items[2]).toMatchObject({ result: { output: "ok" } });
  });
  it("shows a tool that was already running when we joined, once it ends", () => {
    const s = reduceEvent(initialState(), { type: "tool.complete", payload: { tool_id: "c1", name: "write_file", args: { path: "a" }, result: { error: "refusé" } } } as GatewayEvent);
    expect(s.items).toMatchObject([{ kind: "tool", toolId: "c1", name: "write_file", status: "error" }]);
  });
  it("does not show twice what the running turn already wrote", () => {
    const { items } = itemsFromRows(
      [
        { role: "user", text: "vas-y" },
        { role: "assistant", text: "Je regarde le projet." },
        { role: "tool", name: "read_file" },
      ],
      1,
    );
    expect(unseenInflight("Je regarde le projet.J'écris les notes.", items)).toBe("J'écris les notes.");
    expect(unseenInflight("Je regarde le projet.", items)).toBe("");
    expect(unseenInflight("Tout autre texte", items)).toBe("Tout autre texte");
    // Un tour précédent qui disait la même chose ne compte pas.
    const again = itemsFromRows([{ role: "assistant", text: "Bonjour." }, { role: "user", text: "encore" }], 1);
    expect(unseenInflight("Bonjour.", again.items)).toBe("Bonjour.");
  });
});

describe("session totals", () => {
  it("reads the session totals from session.info and keeps the context gauge", () => {
    let s = run([ev("message.complete", { text: "x", status: "complete", usage: { context_max: 1000, context_used: 10, context_percent: 1 } })]);
    s = reduceEvent(s, ev("session.info", { usage: { input: 5000, output: 300, calls: 2 } }));
    expect(s.usage).toMatchObject({ contextMax: 1000, inputTokens: 5000, outputTokens: 300, calls: 2 });
    s = reduceEvent(s, ev("session.info", { model: "m" }));
    expect(s.usage.inputTokens).toBe(5000);
  });
});

describe("isCronReport", () => {
  it("reconnaît l'en-tête d'une livraison cron, pas un message ordinaire", async () => {
    const { isCronReport } = await import("./conversation");
    expect(isCronReport("[Scheduled job « veille » — result]\n\n# Titre")).toBe(true);
    expect(isCronReport("bonjour\n[Scheduled job « x » — result]\n")).toBe(false);
    expect(isCronReport("# Titre")).toBe(false);
  });
});

describe("learnSummary", () => {
  it("says what the review wrote, or why it did nothing", async () => {
    const { learnSummary } = await import("./conversation");
    expect(learnSummary({ remembered: ["user: a", "user: b"], skills: [{ name: "deploy" }] })).toBe("2 notes ajoutées à la mémoire\u00a0; skill créé\u00a0: deploy");
    expect(learnSummary({})).toContain("Rien de nouveau");
    expect(learnSummary({ notes: ["memory: memory is off"] })).toContain("memory is off");
  });
});

describe("providerErrorText 403", () => {
  it("shows the provider's reason when it gave one, else the generic advice", async () => {
    const { providerErrorText } = await import("./conversation");
    expect(providerErrorText("the provider denied access (HTTP 403): Key limit exceeded")).toContain(
      "Key limit exceeded",
    );
    const generic = providerErrorText(
      "the provider denied access (HTTP 403): the key may not be allowed for this model",
    );
    expect(generic).toContain("vérifiez la clé");
  });
});

describe("routing (auto)", () => {
  it("attaches the evaluated tier and effort to the first answer only", () => {
    const s = run([
      ev("status.update", { kind: "routed", tier: "complex", effort: "high", model: "m" }),
      ev("message.delta", { text: "a" }),
      ev("tool.start", { name: "t", id: "1" }),
      ev("message.delta", { text: "b" }),
    ]);
    const a = s.items.filter((i) => i.kind === "assistant");
    expect(a[0]).toMatchObject({ route: { tier: "complex", effort: "high" } });
    expect(a[1]).not.toHaveProperty("route", expect.anything());
  });

  it("flags a verdict that came from the fallback tier", () => {
    const s = run([
      ev("status.update", { kind: "routed", tier: "intermediate", effort: "medium", model: "m", fallback: "error" }),
      ev("message.delta", { text: "a" }),
    ]);
    expect(s.items[0]).toMatchObject({ route: { tier: "intermediate", fallback: true } });
  });
});

describe("providerErrorText 400 et 401", () => {
  it("garde la raison du fournisseur, dans la langue de l'interface", async () => {
    const { providerErrorText } = await import("./conversation");
    expect(providerErrorText("the provider rejected the request (HTTP 400): bad tool")).toBe("Le fournisseur a refusé la requête (HTTP 400)\u00a0: bad tool");
    expect(providerErrorText("the provider rejected the credentials (HTTP 401): bad key")).toBe("Le fournisseur a rejeté la clé d'API (HTTP 401)\u00a0: bad key");
  });
});
