import { afterEach, describe, expect, it } from "vitest";
import { _setLocaleForTest } from "./i18n";
import { humanValue, humanize, META, metaOf, PANELS, orderOf, sectionOf, SECTIONS, STANDARD, txt, unitLabel } from "./configMeta";

afterEach(() => _setLocaleForTest("fr"));

describe("configMeta", () => {
  it("puts every card in a known section", () => {
    const ids = new Set(SECTIONS.map((s) => s.id));
    for (const k of Object.keys(META)) expect(ids.has(sectionOf(k)), k).toBe(true);
  });

  it("gives every card a French and an English label and help of the same shape", () => {
    for (const [k, m] of Object.entries(META)) {
      expect(m.label[0].trim(), k).not.toBe("");
      expect(m.label[1].trim(), k).not.toBe("");
      if (m.help) {
        expect(m.help[0].trim(), k).not.toBe("");
        expect(m.help[1].trim(), k).not.toBe("");
      }
    }
  });

  it("never shows a YAML key as a label", () => {
    for (const [k, m] of Object.entries(META)) {
      expect(m.label[0], k).not.toMatch(/^[a-z_]+(\.[a-z_]+)+$/);
      expect(m.label[0], k).not.toContain("_");
    }
  });

  it("lists the options of every enum and multi-choice setting", () => {
    for (const [k, m] of Object.entries(META)) {
      if (m.kind === "enum" || m.kind === "multi") expect(m.options?.length, k).toBeGreaterThan(1);
    }
  });

  it("reads the label in the language of the interface", () => {
    expect(txt(META["auth.allowed_logins"]!.label)).toBe("Utilisateurs autorisés");
    _setLocaleForTest("en");
    expect(txt(META["auth.allowed_logins"]!.label)).toBe("Allowed users");
  });

  it("falls back on the value for a setting without a card", () => {
    const n = metaOf("nouvelle.section.max_widgets", 3, 3);
    expect(n.known).toBe(false);
    expect(n.kind).toBe("int");
    expect(n.label[0]).toBe("Max widgets");
    expect(metaOf("x.flag", true, false).kind).toBe("bool");
    expect(metaOf("x.names", ["a"], []).kind).toBe("list");
    // Une liste de règles (objets) s'édite en JSON, même si la fiche dit « liste ».
    expect(metaOf("auth.allowed_logins", [{ a: 1 }], []).kind).toBe("json");
    expect(humanize("mcp.max_live")).toBe("Max live");
  });

  it("orders settings as the catalogue is written, unknown ones last", () => {
    expect(orderOf("auth.allowed_logins")).toBeLessThan(orderOf("auth.operators"));
    expect(orderOf("inconnu")).toBeGreaterThan(orderOf("vault.key_file"));
  });

  it("puts the usual settings before the advanced ones, in every section", () => {
    for (const sec of SECTIONS) {
      const keys = Object.keys(META).filter((k) => sectionOf(k) === sec.id).sort((a, b) => orderOf(a) - orderOf(b));
      const firstAdvanced = keys.findIndex((k) => !STANDARD.has(k));
      expect(keys.slice(firstAdvanced < 0 ? keys.length : firstAdvanced).every((k) => !STANDARD.has(k)), sec.id).toBe(true);
    }
  });

  it("orders what matters most first inside a section", () => {
    // Les dossiers accessibles avant le reste des outils ; la recherche avant la lecture web.
    expect(orderOf("tools.roots")).toBeLessThan(orderOf("tools.max_rounds"));
    expect(orderOf("web.search.provider")).toBeLessThan(orderOf("web.extract.enabled"));
    // Les crochets suivent un tour ; l'infrastructure ferme son groupe.
    expect(orderOf("hooks.pre_llm_call")).toBeLessThan(orderOf("hooks.session_end"));
    expect(orderOf("tools.socket")).toBeGreaterThan(orderOf("tools.process.pty"));
    expect(orderOf("mcp.enabled")).toBeLessThan(orderOf("mcp.socket"));
    // Les routes suivent les familles de l'écran Modèles.
    expect(orderOf("routing.title")).toBeLessThan(orderOf("routing.vision"));
    expect(orderOf("routing.vision")).toBeLessThan(orderOf("routing.speech"));
    expect(orderOf("default_model")).toBeLessThan(orderOf("llm.model"));
  });

  it("writes sizes and durations in plain words", () => {
    expect(humanValue(1800, "s")).toBe("30 min");
    expect(humanValue(3600, "s")).toBe("1 h");
    expect(humanValue(26214400, "o")).toBe("25 Mo");
    expect(humanValue(60, "s")).toBe("");
    expect(humanValue(null, "s")).toBe("");
    expect(unitLabel("j")).toBe("jours");
    _setLocaleForTest("en");
    expect(humanValue(26214400, "o")).toBe("25 MB");
    expect(unitLabel("j")).toBe("days");
  });
});

describe("écrans dédiés", () => {
  const ids = Object.keys(PANELS) as (keyof typeof PANELS)[];
  const keys = Object.keys(META);
  it("chaque écran couvre des réglages et aucun réglage n'est dans deux écrans", () => {
    for (const id of ids) expect(keys.filter(PANELS[id].match).length, id).toBeGreaterThan(0);
    for (const k of keys) expect(ids.filter((id) => PANELS[id].match(k)), k).toSatisfy((l: string[]) => l.length <= 1);
  });
  it("range les clés attendues dans le bon écran", () => {
    expect(PANELS.identity.match("enterprise.scim.enabled")).toBe(true);
    expect(PANELS.identity.match("auth.allowed_logins")).toBe(true);
    expect(PANELS.identity.match("enterprise.user_daily_usd")).toBe(false);
    expect(PANELS.budgets.match("enterprise.user_daily_usd")).toBe(true);
    expect(PANELS.budgets.match("budget.turn_usd")).toBe(true);
    expect(PANELS.audit.match("db_backup.keep")).toBe(true);
    expect(PANELS.audit.match("retention.sessions_days")).toBe(true);
    expect(PANELS.mcp.match("tools.mcp_code_mode")).toBe(true);
    expect(PANELS.mcp.match("mcp.call_timeout_s")).toBe(true);
    expect(PANELS.models.match("default_model")).toBe(true);
    expect(PANELS.models.match("fallback.chain")).toBe(sectionOf("fallback.chain") === "models");
    expect(PANELS.skills.match("skills.hub_enabled")).toBe(sectionOf("skills.hub_enabled") === "skills");
    expect(PANELS.system.match("server.listen")).toBe(true);
    expect(PANELS.system.match("backup.repo")).toBe(true);
    expect(PANELS.system.match("db_backup.keep")).toBe(false);
  });
  it("les titres existent en français et en anglais", () => {
    for (const id of ids) for (const t of [PANELS[id].title, PANELS[id].help]) expect(t[0] && t[1]).toBeTruthy();
  });
});
