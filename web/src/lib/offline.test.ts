import { expect, test } from "vitest";
import { assetsOf, merge, type Copy } from "./offline";

const copy = (id: string, at: number, text: string): Copy => ({ id, title: id, at, messages: [{ role: "user", text, at }], cut: false });

test("l'appareil garde ce que le serveur nomme, et rien d'autre", () => {
  const have = [copy("a", 1, "ancien"), copy("b", 2, "inchangé"), copy("effacée", 3, "x")];
  const kept = merge(have, {
    conversations: [{ id: "a", title: "A", at: 9 }, { id: "b", title: "B renommée", at: 2 }, { id: "sans copie", title: "?", at: 1 }],
    copies: [{ id: "a", messages: [{ role: "user", text: "nouveau", at: 9 }], cut: true }],
  });
  expect(kept.map((c) => [c.id, c.title, c.at, c.messages[0]!.text, c.cut])).toEqual([
    ["a", "A", 9, "nouveau", true],
    ["b", "B renommée", 2, "inchangé", false],
  ]);
  expect(merge(have, { conversations: [], copies: [] })).toEqual([]);
});

test("les fichiers d'une page exportée", () => {
  const html = '<link href="/_next/static/css/a.css"/><script src="/_next/static/chunks/b.js"></script><script src="/_next/static/chunks/b.js"></script><a href="/today/">x</a>';
  expect(assetsOf(html)).toEqual(["/_next/static/css/a.css", "/_next/static/chunks/b.js", "/icon.svg", "/fonts/inter-latin.woff2", "/fonts/jetbrains-mono-latin.woff2"]);
});
