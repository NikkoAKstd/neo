"use client";

import { askConfirm } from "../Dialogs";
import { decimal } from "@/lib/numbers";
import { colon, tr } from "@/lib/i18n";
import { useEffect, useState, type CSSProperties } from "react";
import {
  ACCENTS,
  COLORS_EVENT,
  COLOR_KEYS,
  DEFAULTS,
  SCHEMES,
  applyColors,
  contrast,
  isHex,
  loadColors,
  previewVars,
  type ColorKey,
  type Custom,
  type Scheme,
} from "@/lib/colors";
import { currentTheme } from "@/lib/theme";
import { DEFAULT_MOD_NAME, downloadModZip, themeJson, validModName } from "@/lib/colorsMod";
import { Info } from "../Info";

const SCHEME_LABEL: Record<Scheme, string> = { dark: tr("Sombre"), light: tr("Clair") };

const LABEL: Record<ColorKey, { name: string; hint: string }> = {
  accent: { name: tr("Accent"), hint: tr("Boutons, sélection, liens") },
  bg: { name: tr("Fond"), hint: tr("Zone de conversation et des pages") },
  panel: { name: tr("Volets"), hint: tr("Menu latéral, listes, survol") },
  raised: { name: tr("Cartes"), hint: tr("Cartes, menus, fenêtres") },
  text: { name: tr("Texte"), hint: tr("Texte principal") },
  muted: { name: tr("Texte atténué"), hint: tr("Légendes, aides, titres de colonnes") },
  line: { name: tr("Bordures"), hint: tr("Traits et séparateurs") },
};

/** Une ligne par couleur : sélecteur, code hexadécimal, retour à la valeur d'origine. */
function ColorRow({ k, scheme, value, onChange }: { k: ColorKey; scheme: Scheme; value: string | undefined; onChange: (v: string | undefined) => void }) {
  const shown = value ?? DEFAULTS[scheme][k];
  const [text, setText] = useState(shown);
  useEffect(() => setText(shown), [shown]);
  const commit = (s: string) => {
    const t = (s.startsWith("#") ? s : `#${s}`).toLowerCase();
    if (isHex(t)) onChange(t === DEFAULTS[scheme][k] ? undefined : t);
    else setText(shown);
  };
  return (
    <div className="color-row">
      <label className="color-main">
        <input type="color" className="color-swatch" value={shown} aria-label={LABEL[k].name} onChange={(e) => onChange(e.target.value)} />
        <span>
          <b>{LABEL[k].name}</b>
          <span className="muted small">{LABEL[k].hint}</span>
        </span>
      </label>
      <input
        className="input color-hex"
        value={text}
        spellCheck={false}
        maxLength={7}
        aria-label={tr("Code couleur de {0}", LABEL[k].name)}
        onChange={(e) => setText(e.target.value)}
        onBlur={(e) => commit(e.target.value)}
        onKeyDown={(e) => e.key === "Enter" && commit(text)}
      />
      <button type="button" className="btn ghost sm" disabled={value === undefined} onClick={() => onChange(undefined)} title={tr("Revenir à la couleur d'origine")}>
        {tr("Rétablir")}
      </button>
    </div>
  );
}

/** Verdict de lisibilité (WCAG AA : 4,5 pour le texte courant). */
function Check({ label, ratio }: { label: string; ratio: number }) {
  const ok = ratio >= 4.5;
  return (
    <li className={ok ? "t-ok" : "error"}>
      {ok ? "✓" : "!"} {label}{colon()}{decimal(ratio)}:1{ok ? "" : ` — ${tr("trop faible pour lire confortablement")}`}
    </li>
  );
}

/** Personnalisation des couleurs, une palette pour le thème sombre et une pour le clair, avec aperçu en direct. */
export function ColorsPanel() {
  const [custom, setCustom] = useState<Custom>({});
  const [scheme, setScheme] = useState<Scheme>("dark");
  const [modName, setModName] = useState(DEFAULT_MOD_NAME);
  const [exported, setExported] = useState(false);
  useEffect(() => {
    setCustom(loadColors());
    // On propose d'abord la palette du thème en cours (le « Système » suit l'appareil).
    const t = currentTheme();
    setScheme(t === "light" || (t === "auto" && window.matchMedia?.("(prefers-color-scheme: light)").matches) ? "light" : "dark");
    const sync = () => setCustom(loadColors());
    window.addEventListener(COLORS_EVENT, sync);
    return () => window.removeEventListener(COLORS_EVENT, sync);
  }, []);
  const palette = custom[scheme] ?? {};
  const set = (k: ColorKey, v: string | undefined) => {
    const p = { ...palette };
    if (v) p[k] = v;
    else delete p[k];
    const next = { ...custom, [scheme]: p };
    if (!Object.keys(p).length) delete next[scheme];
    setCustom(next);
    applyColors(next);
  };
  const reset = () => {
    const next = { ...custom };
    delete next[scheme];
    setCustom(next);
    applyColors(next);
  };
  const eff = { ...DEFAULTS[scheme], ...palette };
  const vars = previewVars(scheme, palette);
  const accentText = vars["--accent-text"] ?? "#ffffff";
  return (
    <section className="panel form" aria-label={tr("Couleurs")}>
      <div className="appearance-row">
        <div>
          <div className="card-title">{tr("Couleurs")} <Info about={tr("Couleurs")}>{tr("Une palette pour le thème sombre, une pour le thème clair. Les teintes voisines (survol, code, relief des boutons) s'ajustent seules.")}</Info></div>
        </div>
        <div className="seg" role="radiogroup" aria-label={tr("Palette à modifier")}>
          {SCHEMES.map((s) => (
            <button key={s} type="button" role="radio" aria-checked={scheme === s} onClick={() => setScheme(s)}>
              {SCHEME_LABEL[s]}
              {custom[s] && <span className="count" aria-label={tr("personnalisée")}>●</span>}
            </button>
          ))}
        </div>
      </div>

      <div className="color-preview" style={vars as CSSProperties} role="img" aria-label={tr("Aperçu de la palette {0}", SCHEME_LABEL[scheme])}>
        <div className="cp-rail">
          <span className="on">{tr("Chat")}</span>
          <span>{tr("Projets")}</span>
          <span>{tr("Tâches")}</span>
        </div>
        <div className="cp-main">
          <div className="cp-bubble">{tr("Peux-tu lancer les tests ?")}</div>
          <div className="cp-card">
            <b>{tr("Approbation requise")}</b>
            <span className="cp-muted">{tr("Lancer la commande dans l'espace de travail")}</span>
            <code className="cp-code">cargo test -p export</code>
            <span className="cp-btn" style={{ color: accentText }}>{tr("Une fois")}</span>
          </div>
        </div>
      </div>

      <div className="color-accents" role="group" aria-label={tr("Accents proposés")}>
        <span className="muted small">{tr("Accents proposés")}</span>
        {ACCENTS[scheme].map((a) => (
          <button key={a} type="button" className={`color-dot${eff.accent === a ? " on" : ""}`} style={{ background: a }} aria-label={a} aria-pressed={eff.accent === a} onClick={() => set("accent", a === DEFAULTS[scheme].accent ? undefined : a)} />
        ))}
      </div>

      <div className="color-list">
        {COLOR_KEYS.map((k) => (
          <ColorRow key={k} k={k} scheme={scheme} value={palette[k]} onChange={(v) => set(k, v)} />
        ))}
      </div>

      <ul className="muted small color-checks">
        <Check label={tr("Texte sur le fond")} ratio={contrast(eff.text, eff.bg)} />
        <Check label={tr("Texte atténué sur le fond")} ratio={contrast(eff.muted, eff.bg)} />
        <Check label={tr("Texte des boutons d'accent")} ratio={contrast(accentText, eff.accent)} />
      </ul>
      <div className="row-actions">
        <button type="button" className="btn" disabled={!custom[scheme]} onClick={() => void askConfirm({ title: tr("Revenir aux couleurs d'origine ?"), help: tr("Les couleurs choisies pour ce thème sont effacées."), ok: tr("Réinitialiser"), danger: true }).then((ok) => void (ok && reset()))}>
          {tr("Rétablir la palette {0}", SCHEME_LABEL[scheme])}
        </button>
      </div>

      <details className="color-export">
        <summary>{tr("Exporter mes couleurs comme mod")}</summary>
        <p className="muted small">
          {tr("Crée un plugin « mod » (plugin.yaml + theme.json) avec vos palettes personnalisées : pour retrouver les mêmes couleurs sur un autre navigateur, ou les partager. Seules les palettes modifiées sont exportées.")}
        </p>
        <div className="row-actions">
          <label>
            {tr("Nom du plugin")}
            <input className="input" value={modName} maxLength={15} spellCheck={false} aria-invalid={!validModName(modName)} onChange={(e) => { setModName(e.target.value.toLowerCase()); setExported(false); }} />
          </label>
          <button
            type="button"
            className="btn primary"
            disabled={!themeJson(custom) || !validModName(modName)}
            onClick={() => setExported(downloadModZip(modName, custom))}
          >
            {tr("Télécharger le .zip")}
          </button>
        </div>
        {!validModName(modName) && <p className="field-error">{tr("Lettres minuscules, chiffres et tirets, 15 caractères au plus.")}</p>}
        {!themeJson(custom) && <p className="muted small">{tr("Personnalisez d'abord au moins une couleur.")}</p>}
        {exported && (
          <p className="small" role="status">
            {tr("Dézippez le dossier « {0} » dans le dossier plugins des données du serveur (ou mettez-le dans un dépôt Git que vous ajoutez comme source de la marketplace), puis activez-le dans Plugins. Un mod-thème s'applique à tous les navigateurs qui se connectent au serveur.", modName)}
          </p>
        )}
      </details>
    </section>
  );
}
