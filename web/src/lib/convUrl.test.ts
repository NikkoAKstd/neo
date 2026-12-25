import { describe, expect, it } from "vitest";
import { isNavigation, wantedFrom, withConversation } from "./convUrl";

describe("adresse de la conversation", () => {
  it("lit la conversation demandée, y compris celle d'une notification", () => {
    expect(wantedFrom("?id=a1")).toBe("a1");
    expect(wantedFrom("?resume=n1")).toBe("n1");
    expect(wantedFrom("")).toBeNull();
  });
  it("pose la conversation ouverte et garde le reste", () => {
    expect(withConversation("https://h.fr/?resume=x&k=1", "a 1")).toBe("https://h.fr/?k=1&id=a+1");
    expect(withConversation("https://h.fr/?id=x", null)).toBe("https://h.fr/");
  });
  it("n'empile l'historique que pour un vrai changement de conversation", () => {
    expect(isNavigation("a", "b", false)).toBe(true);
    expect(isNavigation("a", null, false)).toBe(true);
    expect(isNavigation(null, "b", false)).toBe(true);
    // Le premier message ouvre une session : c'est le même écran.
    expect(isNavigation(null, "b", true)).toBe(false);
    expect(isNavigation("a", "a", false)).toBe(false);
  });
});
