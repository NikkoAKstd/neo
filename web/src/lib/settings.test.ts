import { describe, expect, it } from "vitest";
import { feedActions, healthSummary } from "./settings";


describe("feedActions", () => {
  const e = (event: string, status: string, data: Record<string, unknown>) => ({ id: 1, ts: 0, event, status, title: "t", data, seen: false });
  it("propose de relancer une tâche planifiée en échec seulement", () => {
    expect(feedActions(e("cron.run_finished", "failed", { job_id: "j1" })).map((a) => a.label)).toEqual(["Relancer"]);
    expect(feedActions(e("cron.run_finished", "completed", { job_id: "j1" }))).toEqual([]);
  });
  it("ouvre la conversation sous son propre titre, pas celui de l'événement", async () => {
    const calls: unknown[][] = [];
    const conv = { resume: (...args: unknown[]) => (calls.push(args), Promise.resolve(true)) };
    const [open] = feedActions(e("turn.failed", "", { session_id: "s" }));
    await open!.run(conv as never, { push: () => undefined } as never);
    expect(calls).toEqual([["s"]]);
  });
  it("ouvre la conversation, le tableau, et refuse un lien qui n'est pas http(s)", () => {
    expect(feedActions(e("turn.failed", "", { session_id: "s" })).map((a) => a.label)).toEqual(["Ouvrir"]);
    expect(feedActions(e("kanban.task_blocked", "", {})).map((a) => a.label)).toEqual(["Voir le tableau"]);
    expect(feedActions(e("custom", "", { link: "https://x.org" }))[0]?.href).toBe("https://x.org");
    expect(feedActions(e("custom", "", { link: "javascript:alert(1)" }))).toEqual([]);
  });
});

describe("healthSummary", () => {
  it("rouge s'il y a un échec, ambre pour un avertissement, vert sinon", () => {
    expect(healthSummary({ failed: 1, warned: 2 }).level).toBe("bad");
    expect(healthSummary({ failed: 0, warned: 2 }).level).toBe("warn");
    const ok = healthSummary({ failed: 0, warned: 0 }, { rss_bytes: 52428800, running_turns: 2 });
    expect(ok.level).toBe("ok");
    expect(ok.text).toContain("2 tours en cours");
  });
});
