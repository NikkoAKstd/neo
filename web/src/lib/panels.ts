import { tr } from "@/lib/i18n";
// Mods : panneaux isolés. Le panneau est UNE page HTML autonome, déjà vérifiée par le serveur, jouée dans
// un <iframe sandbox="allow-scripts"> SANS allow-same-origin (origine opaque : ni jeton, ni cookies, ni stockage
// de l'app). Il ne parle que par postMessage ; le shell répond seulement pour les sources que le manifeste
// déclare ET que l'humain a consenties, et ces sources se limitent à `session` et `theme` (état déjà présent
// dans le navigateur, en lecture seule). Aucune écriture, aucun tour lancé. Voir docs/web/extending.md.

import { THEME_TOKENS } from "./mods";

export const PANEL_SOURCES = ["session", "theme"] as const;
export type PanelSource = (typeof PANEL_SOURCES)[number];

export type PanelDecl = { id: string; title: string; data: string[] };

/** CSP posée par le shell, avant tout contenu du panneau : aucun réseau, aucune ressource externe. */
export const PANEL_CSP = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; connect-src 'none'; form-action 'none'; base-uri 'none'";

/** Valeur de l'attribut `sandbox` : des scripts, rien d'autre (surtout pas allow-same-origin). */
export const PANEL_SANDBOX = "allow-scripts";

/** Document injecté dans `srcdoc` : la CSP d'abord, les liens s'ouvrent dans un autre onglet. */
export function buildSrcdoc(html: string, variant: "dark" | "light" = "dark"): string {
  const body = html.replace(/^\s*<!doctype[^>]*>/i, "");
  // `color-scheme` aligné sur la page : sinon le navigateur peint le fond du cadre en blanc opaque.
  return `<!doctype html><meta http-equiv="Content-Security-Policy" content="${PANEL_CSP}"><meta name="color-scheme" content="${variant}"><base target="_blank">${body}`;
}

export type SessionData = {
  model: string;
  profile: string;
  project: string;
  state: string;
  running: boolean;
  context_pct: number | null;
  tokens_in: number;
  tokens_out: number;
  calls: number;
};
export type PanelContext = { session: SessionData; theme: { variant: "dark" | "light"; tokens: Record<string, string> } };

/** Les jetons de couleur courants, lus dans les styles calculés. */
export function readThemeTokens(style: Pick<CSSStyleDeclaration, "getPropertyValue">): Record<string, string> {
  const out: Record<string, string> = {};
  for (const t of THEME_TOKENS) {
    const v = style.getPropertyValue(`--${t}`).trim();
    if (v) out[t] = v;
  }
  return out;
}

export type PanelMessage = { type: "neo:request"; id: string | number; source: string } | { type: "neo:subscribe"; source: string } | { type: "neo:unsubscribe"; source: string };

/** Lit un message venu d'un panneau ; tout ce qui n'est pas du protocole est ignoré. */
export function parseMessage(data: unknown): PanelMessage | null {
  if (!data || typeof data !== "object") return null;
  const m = data as Record<string, unknown>;
  if (typeof m.source !== "string" || m.source.length > 64) return null;
  if (m.type === "neo:request" && (typeof m.id === "string" || typeof m.id === "number")) return { type: "neo:request", id: m.id, source: m.source };
  if (m.type === "neo:subscribe" || m.type === "neo:unsubscribe") return { type: m.type, source: m.source };
  return null;
}

/** Donnée d'une source si elle est déclarée par le panneau ET connue ; sinon `undefined`. */
export function sourceData(source: string, declared: readonly string[], ctx: PanelContext): unknown {
  if (!declared.includes(source)) return undefined;
  if (source === "session") return ctx.session;
  if (source === "theme") return ctx.theme;
  return undefined;
}

/** Réponse à une requête : la donnée, ou un refus sans détail. */
export function answer(msg: { id: string | number; source: string }, declared: readonly string[], ctx: PanelContext) {
  const data = sourceData(msg.source, declared, ctx);
  return data === undefined ? { type: "neo:response", id: msg.id, ok: false, error: tr("source not available") } : { type: "neo:response", id: msg.id, ok: true, data };
}
