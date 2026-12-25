import { describe, expect, it } from "vitest";
import { highlight, languageLabel, languageOf } from "./highlight";

describe("languageOf", () => {
  it("lit la classe posée par react-markdown", () => {
    expect(languageOf("language-rust")).toBe("rust");
    expect(languageOf("foo language-Python bar")).toBe("python");
    expect(languageOf(undefined)).toBeNull();
    expect(languageOf("hljs")).toBeNull();
  });
});

describe("languageLabel", () => {
  it("donne le nom propre, y compris pour les alias", () => {
    expect(languageLabel("rust")).toBe("Rust");
    expect(languageLabel("rs")).toBe("Rust");
    expect(languageLabel("py")).toBe("Python");
    expect(languageLabel("yml")).toBe("YAML");
    expect(languageLabel("sh")).toBe("Bash");
    expect(languageLabel("toml")).toBe("INI / TOML");
  });
  it("garde le nom écrit pour un langage inconnu, et rien sans langage", () => {
    expect(languageLabel("zig")).toBe("zig");
    expect(languageLabel("text")).toBe("Texte");
    expect(languageLabel(null)).toBeNull();
  });
});

describe("highlight", () => {
  it("colore un langage connu", () => {
    const h = highlight('fn main() { println!("x"); }', "rust");
    expect(h).toContain("hljs-keyword");
    expect(h).toContain("hljs-string");
  });
  it("ne devine pas : langage inconnu ou absent → null", () => {
    expect(highlight("x", "zig")).toBeNull();
    expect(highlight("x", null)).toBeNull();
  });
  it("échappe le HTML du code", () => {
    const h = highlight('<script>alert(1)</script>', "xml") ?? "";
    expect(h).not.toContain("<script>");
    expect(h).toContain("&lt;");
  });
});
