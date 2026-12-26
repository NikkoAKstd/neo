import { afterEach, describe, expect, it } from "vitest";
import { EN } from "./i18n.en";
import { colon, nbsp, _setLocaleForTest, browserLocale, intlLocale, resolveLocale, tr, trn } from "./i18n";

afterEach(() => _setLocaleForTest("fr"));

describe("i18n", () => {
  it("follows the browser when no preference is stored", () => {
    expect(browserLocale(["fr-FR", "en"])).toBe("fr");
    expect(browserLocale(["en-US"])).toBe("en");
    expect(browserLocale(["de-DE"])).toBe("en");
    expect(browserLocale([])).toBe("fr");
    expect(resolveLocale("en", ["fr-FR"])).toBe("en");
    expect(resolveLocale("auto", ["fr-CA"])).toBe("fr");
    expect(resolveLocale(null, ["es"])).toBe("en");
  });

  it("translates, fills placeholders and falls back to French", () => {
    expect(tr("Envoyer")).toBe("Envoyer");
    _setLocaleForTest("en");
    expect(tr("Réglages")).toBe("Settings");
    expect(tr("Titre : {0}", "x")).toBe("Title: x");
    expect(tr("Pas encore traduit {0}", 3)).toBe("Pas encore traduit 3");
    expect(intlLocale()).toBe("en-GB");
  });

  it("keeps French punctuation on the same line as the word before it", () => {
    expect(nbsp("C'est lancé : « oui » ? Voir p. 4 ; http://a:1 et a ? b")).toBe("C'est lancé\u00a0: «\u00a0oui\u00a0»\u00a0? Voir p.\u00a04\u00a0; http://a:1 et a\u00a0? b");
    _setLocaleForTest("fr");
    expect(colon()).toBe("\u00a0: ");
    _setLocaleForTest("en");
    expect(colon()).toBe(": ");
    _setLocaleForTest("fr");
    expect(nbsp(":smile: a :b")).toBe(":smile: a :b");
  });

  it("plurals differ between languages for zero", () => {
    expect(trn(0, "{0} session", "{0} sessions")).toBe("0 session");
    _setLocaleForTest("en");
    expect(trn(0, "{0} session", "{0} sessions")).toBe("0 sessions");
    expect(trn(1, "{0} session", "{0} sessions")).toBe("1 session");
  });

  it("never uses a placeholder the French key does not have", () => {
    // A translation may drop a French agreement suffix ({1} = "e"), never invent an argument.
    const holes = (s: string) => new Set([...s.matchAll(/\{\d+\}/g)].map((m) => m[0]));
    const bad = Object.entries(EN).filter(([fr, en]) => [...holes(en)].some((h) => !holes(fr).has(h)));
    expect(bad).toEqual([]);
  });

  it("agrees every (s) with the number before it, in both languages", () => {
    _setLocaleForTest("fr");
    expect(tr("{0} artefact(s) supprimé(s).", 1)).toBe("1 artefact supprimé.");
    expect(tr("{0} artefact(s) supprimé(s).", 0)).toBe("0 artefact supprimé.");
    expect(tr("{0} échec(s), {1} point(s) à voir.", 0, 3)).toBe("0 échec, 3 points à voir.");
    expect(tr("Délai (s)")).toBe("Délai (s)");
    _setLocaleForTest("en");
    expect(tr("{0} artefact(s) supprimé(s).", 1)).toBe("1 artifact deleted.");
    expect(tr("{0} échec(s), {1} point(s) à voir.", 0, 1)).toBe("0 failures, 1 item to check.");
    _setLocaleForTest("fr");
  });
});
