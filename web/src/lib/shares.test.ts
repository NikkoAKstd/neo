import { describe, expect, it } from "vitest";
import { durations, linkOf, onlyHere, parseLink } from "./shares";

const SECRET = `nhk_${"a1".repeat(32)}`;

describe("les liens de lecture", () => {
  it("proposent des durées que le serveur accepte", () => {
    expect(durations(30)).toEqual([1, 7, 30]);
    expect(durations(365)).toEqual([7, 30, 365]);
    expect(durations(7)).toEqual([1, 7]);
    expect(durations(3)).toEqual([1, 3]);
    expect(durations(1)).toEqual([1]);
    expect(durations(0)).toEqual([]);
  });

  it("portent leur secret après le #, et rien d'autre n'est accepté", () => {
    const url = linkOf({ path: `/share/#0011223344556677.${SECRET}` }, "https://neo.exemple.ts.net");
    expect(parseLink(new URL(url).hash)).toEqual({ id: "0011223344556677", secret: SECRET });
    expect(new URL(url).search + new URL(url).pathname).toBe("/share/");
    for (const bad of ["", "#", "#0011223344556677", `#../../x.${SECRET}`, `#0011223344556677.${SECRET}0`]) expect(parseLink(bad)).toBeNull();
  });

  it("préviennent quand l'adresse ne sert qu'ici", () => {
    for (const h of ["localhost", "127.0.0.1", "[::1]"]) expect(onlyHere(h)).toBe(true);
    for (const h of ["neo.exemple.ts.net", "192.168.1.4", "127.exemple.fr".replace("127.", "a127.")]) expect(onlyHere(h)).toBe(false);
  });
});
