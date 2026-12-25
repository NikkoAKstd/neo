import { describe, expect, it } from "vitest";
import { withPreview, resolveVariant, safeMode, statusText, themeVars, toastEvents, toastMessages, type ModView, type StatusFields } from "./mods";

const mod = (o: Partial<ModView>): ModView => ({ name: "m", theme: null, status: null, toasts: null, problems: [], ...o });
const fields: StatusFields = { model: "rapide", profile: "default", project: "", context_pct: 42, tokens_in: 10, tokens_out: 5, calls: 2, state: "" };

describe("mods", () => {
  it("applique les jetons de la variante, le dernier mod gagne, l'accent teinte ses dérivés", () => {
    const v = themeVars([mod({ theme: { dark: { accent: "#33ccff", bg: "#101418" } } }), mod({ theme: { dark: { bg: "#000" }, light: { bg: "#fff" } } })], "dark");
    expect(v["--bg"]).toBe("#000");
    expect(v["--accent"]).toBe("#33ccff");
    expect(v["--accent-soft"]).toContain("#33ccff");
    expect(v["--accent-ink"]).toBe("#33ccff");
    expect(themeVars([mod({ theme: { dark: { accent: "#fff" } } })], "light")).toEqual({});
  });

  it("ignore un jeton inconnu (filet côté client)", () => {
    expect(themeVars([mod({ theme: { dark: { danger: "#f00", "--x": "1" } } })], "dark")).toEqual({});
  });

  it("résout la variante « auto »", () => {
    expect(resolveVariant("auto", false)).toBe("light");
    expect(resolveVariant("auto", true)).toBe("dark");
    expect(resolveVariant("light", true)).toBe("light");
  });

  it("remplit le gabarit sans rien interpréter", () => {
    expect(statusText("{model} · {context_pct}% · {project}", fields)).toBe("rapide · 42%");
    expect(statusText("{model} · profil {profile}", { ...fields, model: "" })).toBe("profil default");
    expect(statusText("<b>{model}</b> {inconnu}", fields)).toBe("<b>rapide</b>");
    expect(statusText("{context_pct}%", { ...fields, context_pct: null })).toBe("%");
  });

  it("détecte la fin de tour, la coupure et le retour", () => {
    const open = { conn: "open", running: false };
    expect(toastEvents(null, open, null, 0)).toEqual([]);
    expect(toastEvents({ conn: "open", running: true }, open, 1000, 91_000)).toEqual([{ on: "turn_end", seconds: 90 }]);
    expect(toastEvents(open, { conn: "closed", running: false }, null, 0)).toEqual([{ on: "connection_lost", seconds: 0 }]);
    expect(toastEvents({ conn: "closed", running: false }, open, null, 0)).toEqual([{ on: "connection_restored", seconds: 0 }]);
    // Un tour qui s'arrête parce que le socket tombe n'est pas une « fin de tour ».
    expect(toastEvents({ conn: "open", running: true }, { conn: "closed", running: false }, 0, 5000).map((e) => e.on)).toEqual(["connection_lost"]);
  });

  it("n'affiche un toast de fin de tour qu'au-delà de min_seconds", () => {
    const m = mod({ toasts: [{ on: "turn_end", min_seconds: 60, message: "Terminé" }] });
    expect(toastMessages([m], [{ on: "turn_end", seconds: 30 }])).toEqual([]);
    expect(toastMessages([m], [{ on: "turn_end", seconds: 61 }])).toEqual(["Terminé"]);
  });

  it("?safe=1 coupe les mods pour l'onglet, ?safe=0 les rend", () => {
    const data: Record<string, string> = {};
    const store = { getItem: (k: string) => data[k] ?? null, setItem: (k: string, v: string) => void (data[k] = v), removeItem: (k: string) => void delete data[k] };
    expect(safeMode("", store)).toBe(false);
    expect(safeMode("?safe=1", store)).toBe(true);
    expect(safeMode("", store)).toBe(true);
    expect(safeMode("?safe=0", store)).toBe(false);
    expect(safeMode("", store)).toBe(false);
  });

  it("l'aperçu remplace l'actif du même nom, passe en dernier et ne sonne jamais", () => {
    const active = [mod({ name: "a", theme: { dark: { bg: "#111" } } }), mod({ name: "b" })];
    const p = mod({ name: "a", theme: { dark: { bg: "#222" } }, toasts: [{ on: "turn_end", min_seconds: 0, message: "x" }] });
    const m = withPreview(active, p);
    expect(m.map((x) => x.name)).toEqual(["b", "a"]);
    expect(themeVars(m, "dark")["--bg"]).toBe("#222");
    expect(toastMessages(m, [{ on: "turn_end", seconds: 5 }])).toEqual([]);
    expect(withPreview(active, null)).toBe(active);
  });
});
