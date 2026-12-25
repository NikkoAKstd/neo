import { describe, expect, it } from "vitest";
import { appendDictation } from "./voice";

describe("appendDictation", () => {
  it("sépare d'un espace et ignore le vide", () => {
    expect(appendDictation("", " bonjour ")).toBe("bonjour");
    expect(appendDictation("Salut", "toi")).toBe("Salut toi");
    expect(appendDictation("Salut\n", "toi")).toBe("Salut\ntoi");
    expect(appendDictation("Salut", "  ")).toBe("Salut");
  });
});
