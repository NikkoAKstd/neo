// Langue de l'interface. La clé d'une traduction est le texte français lui-même : `tr("Envoyer")` rend
// « Envoyer » en français et « Send » en anglais (dictionnaire `i18n.en.ts`). Un texte sans traduction reste en
// français : rien ne casse quand on ajoute un écran avant sa traduction.
//
// `{0}`, `{1}`… sont remplacés par les arguments : `tr("{0} sessions", n)`.
//
// La langue vient de `localStorage` (`neo.locale` : `fr`, `en` ou `auto`) ; `auto` (défaut) suit le
// navigateur : français pour un navigateur en français, anglais sinon. Changer de langue recharge la page.

import { EN } from "./i18n.en";

export type Locale = "fr" | "en";
export type LocalePref = Locale | "auto";

export const LOCALE_KEY = "neo.locale";

export function browserLocale(langs: readonly string[] | undefined): Locale {
  const first = (langs ?? []).find((l) => typeof l === "string" && l.length > 0) ?? "fr";
  return first.toLowerCase().startsWith("fr") ? "fr" : "en";
}

export function resolveLocale(pref: string | null | undefined, langs: readonly string[] | undefined): Locale {
  if (pref === "fr" || pref === "en") return pref;
  return browserLocale(langs);
}

/** Cookie que le serveur lit pour servir la page pré-rendue dans la bonne langue (`out/` ou `out/_en/`). */
export const LOCALE_COOKIE = "neo.locale";

function initial(): Locale {
  // Pré-rendu : `npm run build` construit la page deux fois, en français puis en anglais (scripts/build.mjs).
  if (typeof window === "undefined") return process.env.NEO_BUILD_LOCALE === "en" ? "en" : "fr";
  try {
    return resolveLocale(window.localStorage.getItem(LOCALE_KEY), window.navigator.languages ?? [window.navigator.language]);
  } catch {
    return "fr";
  }
}

/** Le cookie suit la préférence enregistrée (absent : `auto`, le serveur suit alors `Accept-Language`). */
function syncCookie(pref: LocalePref): void {
  try {
    const has = document.cookie.split("; ").find((c) => c.startsWith(`${LOCALE_COOKIE}=`))?.slice(LOCALE_COOKIE.length + 1);
    if (pref === "auto") {
      if (has) document.cookie = `${LOCALE_COOKIE}=; path=/; max-age=0; samesite=lax`;
    } else if (has !== pref) {
      document.cookie = `${LOCALE_COOKIE}=${pref}; path=/; max-age=31536000; samesite=lax`;
    }
  } catch {
    /* cookies indisponibles : la page peut arriver dans l'autre langue, React la refait */
  }
}

let current: Locale = initial();
if (typeof document !== "undefined") {
  document.documentElement.lang = current;
  syncCookie(localePref());
}

export function locale(): Locale {
  return current;
}

/** La préférence enregistrée (`auto` quand rien n'est choisi). */
export function localePref(): LocalePref {
  if (typeof window === "undefined") return "auto";
  try {
    const v = window.localStorage.getItem(LOCALE_KEY);
    return v === "fr" || v === "en" ? v : "auto";
  } catch {
    return "auto";
  }
}

/** Enregistre la préférence et recharge la page (tous les textes sont relus). */
export function setLocalePref(pref: LocalePref): void {
  try {
    if (pref === "auto") window.localStorage.removeItem(LOCALE_KEY);
    else window.localStorage.setItem(LOCALE_KEY, pref);
  } catch {
    /* stockage indisponible : la langue reste celle du navigateur */
  }
  syncCookie(pref);
  window.location.reload();
}

/** Pour les tests : force la langue. */
export function _setLocaleForTest(l: Locale): void {
  current = l;
}

function fill(s: string, args: readonly unknown[]): string {
  if (args.length === 0) return s;
  // « {0} fichier(s) ajouté(s) » : chaque « (s) » s'accorde avec le dernier nombre qui le précède. Sans nombre, il reste.
  let n: number | null = null;
  return s.replace(/\{(\d+)\}|\((e?s)\)/g, (m, i: string | undefined, plural: string | undefined) => {
    if (plural) return n === null ? m : isSingular(n) ? "" : plural;
    const v = args[Number(i)];
    if (typeof v === "number") n = v;
    return v === undefined ? m : String(v);
  });
}

/** Singulier pour 0 et 1 en français, pour 1 seulement en anglais. */
const isSingular = (n: number): boolean => (current === "en" ? n === 1 : Math.abs(n) < 2);

/** Typographie française : pas de retour à la ligne avant « : ; ! ? » » ni après « « », ni dans « p. 4 ». */
export const nbsp = (s: string): string =>
  s.replace(/ (?=[:;!?»](?:\s|$|[.,)]))/g, "\u00a0").replace(/« /g, "«\u00a0").replace(/\bp\. (?=\d)/g, "p.\u00a0");

const typed = new Map<string, string>();
function typeset(fr: string): string {
  let s = typed.get(fr);
  if (s === undefined) typed.set(fr, (s = nbsp(fr)));
  return s;
}

/** Le texte `fr` dans la langue de l'interface. */
export function tr(fr: string, ...args: unknown[]): string {
  const s = current === "en" ? (EN[fr] ?? fr) : typeset(fr);
  return fill(s, args);
}

/** Le deux-points entre un libellé et sa valeur : précédé d'une espace insécable en français, collé en anglais. */
export const colon = (): string => (current === "en" ? ": " : "\u00a0: ");

/** Choisit entre deux formes selon `n` (singulier pour 0 et 1 en français, 1 seulement en anglais). */
export function trn(n: number, one: string, many: string): string {
  return tr(isSingular(n) ? one : many, n);
}

/** Formatage de dates et de nombres dans la langue de l'interface. */
export function intlLocale(): string {
  return current === "en" ? "en-GB" : "fr-FR";
}
