import { describe, expect, it } from "vitest";
import { linkParts } from "./linkify";

describe("linkParts", () => {
  it("links only web addresses, without the punctuation after them", () => {
    expect(linkParts("Nos règles : https://exemple.fr/ia. Merci")).toEqual([{ text: "Nos règles : " }, { text: "https://exemple.fr/ia", href: "https://exemple.fr/ia" }, { text: ". Merci" }]);
  });
  it("leaves markup and other schemes as text", () => {
    expect(linkParts("<b>x</b> javascript:alert(1)")).toEqual([{ text: "<b>x</b> javascript:alert(1)" }]);
  });
});
