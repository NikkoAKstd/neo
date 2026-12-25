"use client";

import { localePref, setLocalePref, tr, type LocalePref } from "@/lib/i18n";
import { useEffect, useState } from "react";
import { Switch } from "./common";
import { NOTIFY_KEY } from "@/lib/notify";
import { currentState, disable, enable, sendTest, type PushState } from "@/lib/webpush";
import { errorText } from "@/lib/rpc";
import { ago } from "@/lib/sessions";
import { disableOffline, enableOffline, OFFLINE_PAGE, offlineSupported } from "@/lib/offline";
import { useOfflineSince } from "@/lib/useOffline";
import { COLUMNS, LAYOUT_EVENT, applyColumn, currentColumn, type Column } from "@/lib/layout";
import { EffortFxPanel } from "./EffortFxPanel";
import { REASONINGS, applyReasoning, useReasoning } from "@/lib/reasoning";
import { DENSITIES, DENSITY_EVENT, applyDensity, currentDensity, type Density } from "@/lib/density";
import { ColorsPanel } from "./ColorsPanel";
import { THEME_EVENT, applyTheme, currentTheme, type Theme } from "@/lib/theme";
import { Info } from "../Info";

const THEMES: Array<{ id: Theme; label: string; hint: string }> = [
  { id: "dark", label: tr("Sombre"), hint: tr("Par défaut, pour les longues sessions") },
  { id: "light", label: tr("Clair"), hint: tr("Fond clair") },
  { id: "auto", label: tr("Système"), hint: tr("Suit le réglage de votre appareil") },
];

const LANGUAGES: Array<{ id: LocalePref; label: string; hint: string }> = [
  { id: "auto", label: tr("Auto"), hint: tr("Suit la langue du navigateur") },
  { id: "fr", label: "Français", hint: tr("Interface en français") },
  { id: "en", label: "English", hint: tr("Interface en anglais") },
];

function Choice<T extends string>({ label, value, options, onChange }: { label: string; value: T; options: Array<{ id: T; label: string; hint: string }>; onChange: (v: T) => void }) {
  // Seul le choix « du serveur » a besoin d'être dit : il ne montre pas sa valeur. Le reste est dans l'infobulle.
  const hint = options.find((o) => o.id === value && o.id === "server")?.hint;
  return (
    <div className="appearance-row">
      <div>
        <div className="card-title">{label}</div>
        {hint && <div className="muted small">{hint}</div>}
      </div>
      <div className="seg" role="radiogroup" aria-label={label}>
        {options.map((o) => (
          <button key={o.id} type="button" role="radio" aria-checked={value === o.id} title={o.hint} onClick={() => onChange(o.id)}>
            {o.label}
          </button>
        ))}
      </div>
    </div>
  );
}

type NotifyState = "unsupported" | "denied" | "off" | "on";

function readNotify(): NotifyState {
  if (typeof Notification === "undefined") return "unsupported";
  if (Notification.permission === "denied") return "denied";
  try {
    return Notification.permission === "granted" && localStorage.getItem(NOTIFY_KEY) === "1" ? "on" : "off";
  } catch {
    return "off";
  }
}

/** Notifications du navigateur : la permission se demande ici, sur un clic, jamais d'office. */
function NotifyRow() {
  const [state, setState] = useState<NotifyState>("off");
  useEffect(() => setState(readNotify()), []);
  const toggle = async (on: boolean) => {
    try {
      if (!on) localStorage.setItem(NOTIFY_KEY, "0");
      else {
        const p = await Notification.requestPermission();
        if (p === "granted") localStorage.setItem(NOTIFY_KEY, "1");
      }
    } catch {
      /* stockage ou notifications indisponibles */
    }
    setState(readNotify());
  };
  const blocked = state === "unsupported" ? tr("Indisponibles dans ce navigateur") : state === "denied" ? tr("Refusées dans ce navigateur") : "";
  const hint =
    state === "unsupported"
      ? tr("Ce navigateur ne propose pas les notifications (elles demandent aussi une page en https).")
      : state === "denied"
      ? tr("Refusées dans ce navigateur : autorisez-les dans les réglages du site pour les activer ici.")
      : tr("Une notification quand un tour long se termine ou qu'une demande attend votre réponse, seulement si l'onglet est caché.");
  return (
    <div className="appearance-row">
      <div>
        <div className="card-title">{tr("Notifications")} <Info about={tr("Notifications")}>{hint}</Info></div>
        {blocked && <div className="muted small">{blocked}</div>}
      </div>
      <Switch on={state === "on"} label={tr("Notifications du navigateur")} disabled={state === "unsupported" || state === "denied"} onChange={(v) => void toggle(v)} />
    </div>
  );
}

/** Web Push : la notification arrive même WebUI fermée. Sur iPhone, il faut d'abord ajouter Neo à l'écran d'accueil. */
function PushRow() {
  const [state, setState] = useState<PushState | null>(null);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState("");
  const refresh = () => currentState().then(setState, () => setState("unsupported"));
  useEffect(() => void refresh(), []);
  const run = async (f: () => Promise<void>, ok = "") => {
    setBusy(true);
    setMsg("");
    try {
      await f();
      setMsg(ok);
    } catch (e) {
      setMsg(errorText(e));
    }
    await refresh();
    setBusy(false);
  };
  if (state === null) return null;
  const blocked = state === "needs-install" ? tr("Ajoutez d'abord Neo à l'écran d'accueil") : state === "unsupported" ? tr("Indisponibles dans ce navigateur") : state === "denied" ? tr("Refusées sur cet appareil") : "";
  const hint =
    state === "needs-install"
      ? tr("Sur iPhone, ouvrez cette page dans Safari, touchez Partager puis « Sur l'écran d'accueil », et ouvrez Neo depuis cette icône : les notifications se règlent alors ici (iOS 16.4 ou plus).")
      : state === "unsupported"
      ? tr("Ce navigateur ne propose pas les notifications push (elles demandent aussi une page en https).")
      : state === "denied"
      ? tr("Refusées pour ce site : autorisez-les dans les réglages de l'appareil (Réglages > Notifications > Neo) pour les activer.")
      : tr("Une notification sur ce téléphone quand un tour se termine, qu'une approbation ou une question attend, même application fermée. Elle est chiffrée de bout en bout : seul cet appareil la lit.");
  return (
    <div className="appearance-row">
      <div>
        <div className="card-title">{tr("Notifications sur ce téléphone")} <Info about={tr("Notifications sur ce téléphone")}>{hint}</Info></div>
        {blocked && <div className="muted small">{blocked}</div>}
        {msg && <div className="small" role="status">{msg}</div>}
        {state === "on" && (
          <button type="button" className="btn" disabled={busy} onClick={() => void run(sendTest, tr("Notification envoyée."))}>
            {tr("Envoyer un essai")}
          </button>
        )}
      </div>
      <Switch
        on={state === "on"}
        label={tr("Notifications push")}
        disabled={busy || state === "unsupported" || state === "needs-install" || state === "denied"}
        onChange={(v) => void run(v ? enable : disable)}
      />
    </div>
  );
}

/** Le texte des dernières conversations, gardé sur cet appareil pour être lu sans réseau. */
function OfflineRow() {
  const since = useOfflineSince();
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const [can, setCan] = useState(true);
  useEffect(() => setCan(offlineSupported()), []);
  const set = (on: boolean) => {
    setBusy(true);
    setErr("");
    (on ? enableOffline() : disableOffline()).catch((e) => setErr(errorText(e))).finally(() => setBusy(false));
  };
  return (
    <div className="appearance-row" data-tour="offline">
      <div>
        <div className="card-title">
          {tr("Lecture hors connexion")}{" "}
          <Info about={tr("Lecture hors connexion")}>
            {can
              ? tr("Garde sur cet appareil le texte de vos 20 dernières conversations, secrets masqués et sans les fichiers. Toute personne qui ouvre ce navigateur peut le lire. Désactiver efface tout.")
              : tr("Ce navigateur ne le permet pas (il faut une page en https).")}
          </Info>
        </div>
        {!can && <div className="muted small">{tr("Indisponible dans ce navigateur")}</div>}
        {busy && <div className="muted small" role="status">{tr("Copie en cours…")}</div>}
        {!busy && since !== null && since > 0 && (
          <div className="muted small">{tr("À jour {0}", ago(since / 1000))}{" · "}<a href={OFFLINE_PAGE}>{tr("Lire")}</a></div>
        )}
        {err && <div className="error small" role="alert">{err}</div>}
      </div>
      <Switch on={since !== null} label={tr("Lecture hors connexion")} disabled={!can || busy} onChange={set} />
    </div>
  );
}

/** Thème et densité, avec un aperçu qui suit le réglage en direct. Les deux se retiennent dans ce navigateur. */
export function AppearanceTab() {
  const [theme, setTheme] = useState<Theme>("dark");
  const [density, setDensity] = useState<Density>("normal");
  const [column, setColumn] = useState<Column>("normal");
  const [lang, setLang] = useState<LocalePref>("auto");
  const reasoning = useReasoning();
  useEffect(() => {
    setLang(localePref());
    setTheme(currentTheme());
    setDensity(currentDensity());
    setColumn(currentColumn());
    const t = () => setTheme(currentTheme());
    const d = () => setDensity(currentDensity());
    const c = () => setColumn(currentColumn());
    window.addEventListener(THEME_EVENT, t);
    window.addEventListener(DENSITY_EVENT, d);
    window.addEventListener(LAYOUT_EVENT, c);
    return () => {
      window.removeEventListener(THEME_EVENT, t);
      window.removeEventListener(DENSITY_EVENT, d);
      window.removeEventListener(LAYOUT_EVENT, c);
    };
  }, []);
  return (
    <div className="stack-lg">
      <section className="panel form">
        <Choice
          label={tr("Langue")}
          value={lang}
          options={LANGUAGES}
          onChange={(v) => {
            setLang(v);
            setLocalePref(v);
          }}
        />
        <Choice label={tr("Thème")} value={theme} options={THEMES} onChange={applyTheme} />
        <Choice label={tr("Densité")} value={density} options={DENSITIES} onChange={applyDensity} />
        <Choice label={tr("Largeur du texte")} value={column} options={COLUMNS} onChange={applyColumn} />
        <Choice
          label={tr("Raisonnement du modèle")}
          value={reasoning.pref}
          options={[{ id: "server", label: tr("Par défaut"), hint: tr("Le réglage du serveur : {0}", (REASONINGS.find((r) => r.id === reasoning.server)?.label ?? "").toLowerCase()) }, ...REASONINGS]}
          onChange={applyReasoning}
        />
        <NotifyRow />
        <PushRow />
        <OfflineRow />
        <p className="muted small">
          {tr("Réglages de ce navigateur.")}{" "}
          <Info about={tr("Réglages de ce navigateur.")}>
          {tr("Ctrl K ouvre aussi la palette : « densité », « thème ».")}{" "}{tr("Un plugin « mod » activé dans Plugins peut y ajouter un thème, une ligne d'état et des toasts. Si l'interface devient illisible, ajoutez")}{" "}<code>?safe=1</code>{" "}{tr("à l'adresse : tous les mods sont coupés (")}<code>?safe=0</code>{" "}{tr("les rend).")}
          </Info>
        </p>
      </section>
      <EffortFxPanel />
      <ColorsPanel />
      <section className="stack-sm" aria-label={tr("Aperçu")}>
        <h3 className="mdl-h" aria-level={2}>{tr("Aperçu")}</h3>
        <div className="dens-preview">
          <div className="msg user">
            <div className="bubble">{tr("Peux-tu lancer les tests du module d'export ?")}</div>
          </div>
          <details className="tool ok" open>
            <summary>
              <span className="tool-icon">✓</span>
              <span className="tool-name">{tr("bash")}</span>
              <span className="tool-ctx">{tr("cargo test -p export")}</span>
              <span className="tool-time">3,2 s</span>
            </summary>
          </details>
          <div className="msg assistant">
            {tr("Les 14 tests passent. Le plus lent (")}<code>export_large_csv</code>{tr(") prend 1,8 s ; je peux le réduire en limitant le jeu de données si vous le souhaitez.")}
          </div>
        </div>
      </section>
    </div>
  );
}
