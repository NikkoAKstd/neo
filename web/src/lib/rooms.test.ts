import { describe, expect, it } from "vitest";
import { discussionOf, durationOf, handleFor, linesOf, pausedDiscussion, triggerLabel, unseen, type RoomEvent } from "./rooms";

const ev = (seq: number, kind: string, payload: Record<string, unknown>, actor = {}): RoomEvent => ({
  seq,
  event_id: `e${seq}`,
  kind,
  actor,
  payload,
});

describe("linesOf", () => {
  it("keeps messages and failures, drops the bookkeeping", () => {
    const lines = linesOf([
      ev(1, "message.user", { text: "@coder fix it" }, { kind: "user", id: "me" }),
      ev(2, "message.member", { member_id: "m2", text: "done" }),
      ev(3, "turn.settled", { member_id: "m2" }),
      ev(4, "turn.failed", { member_id: "m1", error: "quota" }),
      ev(5, "turn.cancelled", { member_id: "m1", reason: "superseded_by_newer_user_event" }),
      ev(6, "turn.cancelled", { member_id: "m1", reason: "room_stopped" }),
      ev(7, "room.renamed", { name: "Team" }),
    ]);
    expect(lines.map((l) => l.kind)).toEqual(["user", "member", "note", "note", "note"]);
    expect(lines[2]).toMatchObject({ level: "error", text: "quota" });
    expect(lines[3]).toMatchObject({ text: "tour annulé (room_stopped)" });
  });
});

describe("handleFor", () => {
  it("makes a valid handle from a profile name", () => {
    expect(handleFor("Coder Bot")).toBe("coder-bot");
    expect(handleFor("--x")).toBe("x");
    expect(handleFor("é")).toBe("bot");
  });
});

describe("pausedDiscussion", () => {
  const user = ev(1, "message.user", { text: "go", thread_id: "main" });
  const bounded = ev(5, "room.activity", { status: "bounded", discussion_event_id: "e1", thread_id: "main" });
  it("offers Continue after the cap, once per grant", () => {
    expect(pausedDiscussion([user, bounded])).toEqual({ discussionId: "e1", grant: 1, byDuration: false });
    const cont = ev(6, "room.continued", { discussion_event_id: "e1", thread_id: "main", grant: 1 });
    expect(pausedDiscussion([user, bounded, cont])).toBeNull();
    const again = ev(9, "room.activity", { status: "bounded", discussion_event_id: "e1", thread_id: "main" });
    expect(pausedDiscussion([user, bounded, cont, again])).toEqual({ discussionId: "e1", grant: 2, byDuration: false });
  });
  it("is closed by a stop or a newer message of the thread", () => {
    expect(pausedDiscussion([user, bounded, ev(6, "room.stop_requested", {})])).toBeNull();
    expect(pausedDiscussion([user, bounded, ev(6, "message.user", { thread_id: "main" })])).toBeNull();
    expect(pausedDiscussion([user, bounded, ev(6, "message.user", { thread_id: "other" })])).not.toBeNull();
  });
});

describe("discussion et durée d'un salon", () => {
  it("reconnaît un préréglage, un salon ouvert ou une valeur libre", () => {
    expect(discussionOf({ rounds: 6, member_messages: 30, open: false })).toBe("normal");
    expect(discussionOf({ rounds: 3, member_messages: 10, open: false })).toBe("short");
    expect(discussionOf({ rounds: 7, member_messages: 30, open: false })).toBe("custom");
    expect(discussionOf({ rounds: 6, member_messages: 30, open: true })).toBe("open");
    expect(discussionOf(undefined)).toBe("normal");
  });
  it("lit la durée limite (aucune par défaut)", () => {
    expect(durationOf({ duration_s: null })).toBe("0");
    expect(durationOf({ duration_s: 3600 })).toBe("3600");
    expect(durationOf({ duration_s: 1234 })).toBe("custom");
  });
  it("sait si la discussion s'est arrêtée à sa durée limite", () => {
    const user = ev(1, "message.user", { thread_id: "main" });
    const bounded = ev(5, "room.activity", { status: "bounded", reason: "duration", discussion_event_id: "e1", thread_id: "main" });
    expect(pausedDiscussion([user, bounded])?.byDuration).toBe(true);
  });
});

describe("messages automatiques", () => {
  it("garde l'origine d'un message posté par un déclencheur", () => {
    const e = ev(2, "message.user", { text: "[Kanban] tâche bloquée", thread_id: "main", trigger: "kanban:default" }, { kind: "trigger", id: "kanban:default" });
    const [l] = linesOf([e]);
    expect(l).toMatchObject({ kind: "user", trigger: "kanban:default" });
    const [u] = linesOf([ev(3, "message.user", { text: "salut" }, { kind: "user", id: "me" })]);
    expect(u).toMatchObject({ kind: "user", trigger: undefined });
  });
  it("nomme le déclencheur", () => {
    expect(triggerLabel("cron:Digest")).toBe("Tâche planifiée «\u00a0Digest\u00a0»");
    expect(triggerLabel("kanban:default")).toBe("Kanban «\u00a0default\u00a0»");
    expect(triggerLabel("autre")).toBe("autre");
  });
  it("distingue l'arrêt à la durée limite de l'arrêt au plafond", () => {
    const stop = (reason?: string) => linesOf([ev(4, "room.activity", { status: "bounded", ...(reason ? { reason } : {}) })])[0];
    expect(stop("duration")).toMatchObject({ text: "la discussion a atteint sa durée limite" });
    expect(stop("limit")).toMatchObject({ text: "la discussion a atteint son plafond" });
  });
});

describe("unseen", () => {
  it("takes an event once when two reads overlap", () => {
    const log = [ev(4, "message.user", { text: "a" }), ev(5, "message.member", { text: "b" })];
    expect(unseen(log, 3).map((e) => e.seq)).toEqual([4, 5]);
    expect(unseen(log, 5)).toEqual([]);
  });
});
