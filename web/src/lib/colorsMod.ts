// « Exporter mes couleurs comme mod » : un plugin prêt à installer (plugin.yaml + theme.json) qui porte la
// palette personnalisée, pour la retrouver sur un autre navigateur ou la partager. Mêmes règles que le serveur
// (`crates/server/src/plugins/mods.rs`) : seuls les jetons de THEME_TOKENS, valeurs #rrggbb.

import { COLOR_KEYS, SCHEMES, sanitize, schemeVars, type Custom } from "./colors";
import { zip } from "./zip";

/** Les jetons qu'un thème de mod peut régler (le reste des teintes déduites n'est pas exportable). */
export const MOD_TOKENS = ["bg", "panel", "panel-2", "raised", "field", "line", "line-strong", "text", "muted", "faint", "accent", "accent-ink", "accent-text"] as const;

export const DEFAULT_MOD_NAME = "mes-couleurs";

/** Nom de plugin accepté par le serveur : `^[a-z0-9][a-z0-9-]{0,14}$` (et nom du dossier). */
export const validModName = (s: string): boolean => /^[a-z0-9][a-z0-9-]{0,14}$/.test(s);

/** `theme.json` : `{"dark": {jeton: couleur}, "light": {…}}`, seulement les thèmes personnalisés. Vide : `null`. */
export function themeJson(custom: Custom): Record<string, Record<string, string>> | null {
  const clean = sanitize(custom);
  const out: Record<string, Record<string, string>> = {};
  for (const s of SCHEMES) {
    const p = clean[s];
    if (!p || !COLOR_KEYS.some((k) => p[k])) continue;
    const vars = schemeVars(s, p);
    const tokens: Record<string, string> = {};
    for (const t of MOD_TOKENS) {
      const v = vars[`--${t}`];
      if (v) tokens[t] = v;
    }
    out[s] = tokens;
  }
  return Object.keys(out).length ? out : null;
}

/** Les fichiers du plugin, ou `null` sans palette personnalisée ou avec un nom que le serveur refuserait. */
export function modFiles(name: string, custom: Custom): Array<{ name: string; text: string }> | null {
  const theme = themeJson(custom);
  if (!theme || !validModName(name)) return null;
  const yaml = [
    `name: ${name}`,
    "version: 1.0.0",
    "description: Palette de couleurs personnalisée (export de Réglages › Apparence › Couleurs)",
    "mod:",
    "  theme: theme.json",
    "",
  ].join("\n");
  return [
    { name: `${name}/plugin.yaml`, text: yaml },
    { name: `${name}/theme.json`, text: JSON.stringify(theme, null, 2) + "\n" },
  ];
}

/** L'archive ZIP du plugin (un dossier `<nom>/`), ou `null` (voir `modFiles`). */
export function modZip(name: string, custom: Custom): Uint8Array | null {
  const files = modFiles(name, custom);
  return files ? zip(files) : null;
}

/** Télécharge l'archive dans le navigateur. */
export function downloadModZip(name: string, custom: Custom): boolean {
  const data = modZip(name, custom);
  if (!data) return false;
  const url = URL.createObjectURL(new Blob([data as BlobPart], { type: "application/zip" }));
  const a = document.createElement("a");
  a.href = url;
  a.download = `${name}.zip`;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
  return true;
}
