import { beforeEach, describe, expect, it, vi } from "vitest";

const apiJson = vi.fn();
vi.mock("./api", () => ({ apiJson: (...a: unknown[]) => apiJson(...a) }));

import { readTextInfo } from "./files";

const readText = async (p: string) => (await readTextInfo(p)).text;

describe("readTextInfo", () => {
  beforeEach(() => apiJson.mockReset());
  it("lit `text`, le champ que le serveur renvoie", async () => {
    apiJson.mockResolvedValue({ text: "fn main() {}\n", binary: false, truncated: false });
    expect(await readText("@p/src/main.rs")).toBe("fn main() {}\n");
  });
  it("accepte encore `content` et ne rend jamais undefined", async () => {
    apiJson.mockResolvedValue({ content: "ancien" });
    expect(await readText("@p/a")).toBe("ancien");
    apiJson.mockResolvedValue({});
    expect(await readText("@p/a")).toBe("");
  });
  it("refuse un fichier binaire avec un message clair", async () => {
    apiJson.mockResolvedValue({ binary: true, text: "" });
    await expect(readText("@p/blob.bin")).rejects.toThrow("pas du texte");
  });
  it("dit quand seul le début du fichier a été lu", async () => {
    apiJson.mockResolvedValue({ text: "a\n", truncated: true });
    expect(await readTextInfo("@p/long.log")).toEqual({ text: "a\n", truncated: true });
    apiJson.mockResolvedValue({ text: "a\n" });
    expect((await readTextInfo("@p/short.log")).truncated).toBe(false);
  });
});

describe("nameError", () => {
  it("accepts a plain name and refuses the rest", async () => {
    const { nameError } = await import("./files");
    expect(nameError("notes.md")).toBe("");
    expect(nameError("  ")).not.toBe("");
    expect(nameError("..")).not.toBe("");
    expect(nameError("a/b")).not.toBe("");
    expect(nameError("x".repeat(201))).not.toBe("");
  });
});
