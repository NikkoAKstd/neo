import { describe, expect, it } from "vitest";
import { suits } from "./models";

describe("suits", () => {
  it("un modèle de chat convient au texte, pas à l'image ni à la voix", () => {
    expect(suits({ output: "chat" }, "chat")).toBe(true);
    expect(suits({ output: "chat" }, "image")).toBe(false);
    expect(suits({ output: "chat" }, "speech")).toBe(false);
    expect(suits({}, "chat")).toBe(true);
  });
  it("la vision demande un modèle de chat qui lit les images", () => {
    expect(suits({ output: "chat", supports_vision: true }, "vision")).toBe(true);
    expect(suits({ output: "chat", supports_vision: false }, "vision")).toBe(false);
    expect(suits({ output: "image", supports_vision: true }, "vision")).toBe(false);
  });
  it("une dictée attend de la transcription, la lecture une synthèse vocale", () => {
    expect(suits({ output: "transcription" }, "transcription")).toBe(true);
    expect(suits({ output: "speech" }, "transcription")).toBe(false);
    expect(suits({ output: "speech" }, "speech")).toBe(true);
    expect(suits({ output: "chat" }, "chat")).toBe(true);
    expect(suits({ output: "transcription" }, "chat")).toBe(false);
  });
});
