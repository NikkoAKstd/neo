import { describe, expect, it } from "vitest";
import { liveFromRows, onItsPage, sameLive, waitingElsewhere, waitingText } from "./live";

const rows = [
  { id: "rt1", session_key: "a", title: "Audit", status: "waiting", waiting_for: "approval" },
  { id: "rt2", session_key: "b", title: "", status: "waiting", waiting_for: "clarify" },
  { id: "rt3", session_key: "c", title: "Site", status: "running", waiting_for: null },
];

describe("live sessions", () => {
  it("reads the server rows and ignores what it cannot", () => {
    expect(liveFromRows(rows).map((s) => [s.id, s.waiting, s.question])).toEqual([
      ["a", true, false],
      ["b", true, true],
      ["c", false, false],
    ]);
    expect(liveFromRows(undefined)).toEqual([]);
    expect(liveFromRows([null, { status: "waiting" }])).toEqual([]);
  });
  it("tells which ones wait out of sight", () => {
    const all = liveFromRows(rows);
    expect(waitingElsewhere(all, "a").map((s) => s.id)).toEqual(["b"]);
    expect(waitingElsewhere(all, null).map((s) => s.id)).toEqual(["a", "b"]);
    expect(waitingText(all[0]!)).toBe("«\u00a0Audit\u00a0» attend votre accord");
    expect(waitingText(all[1]!)).toBe("«\u00a0Une conversation\u00a0» attend votre réponse");
  });
  it("names the room of a member that waits, and knows when it is on screen", () => {
    const [s] = liveFromRows([{ session_key: "h", title: "Group: room-1", status: "waiting", waiting_for: "approval", room: { id: "room-1", name: "Équipe" } }]);
    expect(waitingText(s!)).toBe("Dans le salon «\u00a0Équipe\u00a0», un agent attend votre accord");
    expect(onItsPage(s!, "/rooms/", "?id=room-1")).toBe(true);
    expect(onItsPage(s!, "/rooms/", "?id=room-2")).toBe(false);
    expect(onItsPage(s!, "/files/", "")).toBe(false);
  });
  it("sees a change only when there is one", () => {
    expect(sameLive(liveFromRows(rows), liveFromRows(rows))).toBe(true);
    expect(sameLive(liveFromRows(rows), liveFromRows([{ ...rows[0], status: "running" }, rows[1], rows[2]]))).toBe(false);
  });
});
