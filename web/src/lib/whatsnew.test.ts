import { describe, expect, it } from "vitest";
import { NEWS, tourHref, tourName, unread } from "./whatsnew";

describe("whatsnew", () => {
  it("tout est nouveau sans mémoire, rien une fois la plus récente lue", () => {
    expect(unread(null)).toHaveLength(NEWS.length);
    expect(unread(NEWS[0]!.id)).toEqual([]);
    expect(unread(NEWS[2]!.id).map((n) => n.id)).toEqual([NEWS[0]!.id, NEWS[1]!.id]);
    expect(unread("inconnu")).toHaveLength(NEWS.length);
  });
  it("construit le lien et filtre le nom d'élément", () => {
    expect(tourHref(NEWS.find((n) => n.id === "journal-actions")!)).toBe("/today/?tour=feed");
    expect(tourName("proj-colors")).toBe("proj-colors");
    expect(tourName('x"],body[')).toBeNull();
    expect(tourName(null)).toBeNull();
  });
  it("les identifiants sont uniques et les repères valides", () => {
    expect(new Set(NEWS.map((n) => n.id)).size).toBe(NEWS.length);
    for (const n of NEWS) expect(tourName(n.tour)).toBe(n.tour);
  });
});
