import { tr } from "@/lib/i18n";
// Mods d'interface (déclaratifs) : ce que `GET /api/dashboard/mods` renvoie est DÉJÀ validé par le serveur
// (jetons connus, couleurs sans fonction imbriquée, gabarits à champs fixes, messages en texte brut). Ici on ne fait
// qu'appliquer : variables CSS, texte de la ligne d'état, toasts. Jamais de HTML, jamais de code du mod.
// Voir docs/web/extending.md.

export type ModTheme = { dark?: Record<string, string>; light?: Record<string, string> };
export type ToastEvent = "turn_end" | "connection_lost" | "connection_restored";
export type ToastRule = { on: ToastEvent; min_seconds: number; message: string };
export type ModView = {
  name: string;
  theme: ModTheme | null;
  status: { template: string } | null;
  toasts: ToastRule[] | null;
  problems: string[];
  /** Panneaux déclarés (la page elle-même n'est servie qu'après consentement). */
  panels?: ModPanel[];
  panels_consented?: boolean;
  /** Hooks proposés, jamais actifs d'eux-mêmes. */
  hooks?: ModHook[];
};
export type ModPanel = { id: string; title: string; data: string[] };
export type ModHook = { event: string; command: string; tools?: string[]; matcher?: string; timeout_s?: number; approved?: boolean };

/** Jetons que le serveur accepte (même liste que `THEME_TOKENS`) ; filet côté client. */
export const THEME_TOKENS = ["bg", "panel", "panel-2", "raised", "field", "line", "line-strong", "text", "muted", "faint", "accent", "accent-ink", "accent-text"] as const;

export const SAFE_KEY = "neo.mods.safe";

/** `?safe=1` démarre la WebUI sans aucun mod (et le retient pour l'onglet) ; `?safe=0` les rend. */
export function safeMode(search: string, store: Pick<Storage, "getItem" | "setItem" | "removeItem">): boolean {
  const v = new URLSearchParams(search).get("safe");
  try {
    if (v === "1") store.setItem(SAFE_KEY, "1");
    else if (v === "0") store.removeItem(SAFE_KEY);
    return store.getItem(SAFE_KEY) === "1";
  } catch {
    return v === "1";
  }
}

/** Variables CSS d'un jeu de mods pour une variante ; le dernier mod l'emporte. `--accent-soft` et `--accent-ring` suivent l'accent. */
export function themeVars(mods: ModView[], variant: "dark" | "light"): Record<string, string> {
  const out: Record<string, string> = {};
  for (const m of mods) {
    for (const [k, v] of Object.entries(m.theme?.[variant] ?? {})) {
      if ((THEME_TOKENS as readonly string[]).includes(k)) out[`--${k}`] = v;
    }
  }
  const accent = out["--accent"];
  if (accent) {
    out["--accent-soft"] = `color-mix(in srgb, ${accent} ${variant === "light" ? 22 : 14}%, transparent)`;
    out["--accent-ring"] = `color-mix(in srgb, ${accent} 40%, transparent)`;
    if (!out["--accent-ink"]) out["--accent-ink"] = accent;
  }
  return out;
}

export function resolveVariant(theme: "dark" | "light" | "auto", prefersDark: boolean): "dark" | "light" {
  return theme === "auto" ? (prefersDark ? "dark" : "light") : theme;
}

export type StatusFields = { model: string; profile: string; project: string; context_pct: number | null; tokens_in: number; tokens_out: number; calls: number; state: string };

/** Remplit un gabarit `{model} · {context_pct}%` ; un champ inconnu ou vide donne du vide, rien n'est interprété. */
export function statusText(template: string, f: StatusFields): string {
  return template
    .replace(/\{([a-z_]+)\}/g, (_, k: string) => {
      const v = (f as Record<string, string | number | null>)[k];
      return v === null || v === undefined ? "" : String(v);
    })
    .replace(/\s+/g, " ")
    .replace(/^[\s·|–—:,-]+|[\s·|–—:,-]+$/g, "");
}

export type ConvSlice = { conn: string; running: boolean };

/** Événements de toast entre deux états ; `runningSince` : instant (ms) où le tour a commencé. */
export function toastEvents(prev: ConvSlice | null, next: ConvSlice, runningSince: number | null, now: number): Array<{ on: ToastEvent; seconds: number }> {
  if (!prev) return [];
  const out: Array<{ on: ToastEvent; seconds: number }> = [];
  if (prev.running && !next.running && next.conn === "open") out.push({ on: "turn_end", seconds: runningSince === null ? 0 : Math.max(0, Math.round((now - runningSince) / 1000)) });
  if (prev.conn === "open" && next.conn !== "open") out.push({ on: "connection_lost", seconds: 0 });
  if (prev.conn !== "open" && next.conn === "open") out.push({ on: "connection_restored", seconds: 0 });
  return out;
}

/** Messages à afficher pour des événements, d'après les règles de tous les mods actifs. */
export function toastMessages(mods: ModView[], events: Array<{ on: ToastEvent; seconds: number }>): string[] {
  const msgs: string[] = [];
  for (const m of mods) {
    for (const r of m.toasts ?? []) {
      if (events.some((e) => e.on === r.on && e.seconds >= r.min_seconds)) msgs.push(r.message);
    }
  }
  return msgs;
}

/** Les mods actifs plus l'aperçu en cours : il remplace l'actif du même nom, et ses toasts ne sonnent jamais. */
export function withPreview(mods: ModView[], preview: ModView | null): ModView[] {
  if (!preview) return mods;
  return [...mods.filter((m) => m.name !== preview.name), { ...preview, toasts: null }];
}

/** Durée d'un aperçu, en millisecondes. */
export const PREVIEW_MS = 30_000;
