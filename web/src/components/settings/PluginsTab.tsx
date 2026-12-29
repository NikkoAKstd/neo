"use client";

import { askConfirm } from "../Dialogs";
import { colon, tr } from "@/lib/i18n";
import { Menu } from "../Menu";
import { ThemePanel } from "./ConfigPanel";
import { useCallback, useEffect, useState } from "react";
import { Err, Switch, useLoad } from "./common";
import { modHook, modPanelConsent, pluginEnable, pluginMod, pluginRemove, plugins } from "@/lib/settings";
import type { ModView } from "@/lib/mods";
import { MODS_EVENT, startPreview } from "@/lib/useMods";
import { MarketplacePanel } from "./MarketplacePanel";
import { errorText } from "@/lib/rpc";
import { Info } from "../Info";

const MOD_PART: Record<string, string> = { theme: tr("thème"), status: tr("ligne d'état"), toasts: "toasts", panels: tr("panneau"), hooks: tr("hooks proposés") };

/** Fiche d'un mod qui apporte un panneau (code dans le navigateur) ou des hooks proposés : consentement et ajout explicites. */
function ModDetails({ name, onError }: { name: string; onError: (e: unknown) => void }) {
  const [v, setV] = useState<ModView | null>(null);
  const [note, setNote] = useState("");
  const load = useCallback(() => void pluginMod(name).then(setV).catch(onError), [name, onError]);
  useEffect(load, [load]);
  if (!v || (!v.panels?.length && !v.hooks?.length)) return null;
  const done = () => (window.dispatchEvent(new Event(MODS_EVENT)), load());
  return (
    <div className="mod-details">
      {(v.panels?.length ?? 0) > 0 && (
        <div className="mod-detail">
          <b>{tr("Panneau")}{v.panels!.length > 1 ? "x" : ""}{colon()}{v.panels!.map((p) => p.title).join(", ")}</b>
          <span className="muted small">
            {tr("Exécute du code dans votre navigateur ; il lit :")}{" "}{[...new Set(v.panels!.flatMap((p) => p.data))].join(", ") || tr("rien")}. <Info about={name}>{tr("Le code tourne dans un cadre isolé : sans accès à vos jetons de connexion, à vos fichiers ni au réseau.")}</Info>
          </span>
          <button type="button" className={v.panels_consented ? "btn ghost" : "btn"} onClick={() => void modPanelConsent(name, !v.panels_consented).then(done).catch(onError)}>
            {v.panels_consented ? tr("Retirer l'autorisation") : tr("Autoriser l'exécution")}
          </button>
        </div>
      )}
      {v.hooks?.map((h, i) => (
        <div className="mod-detail" key={`${h.event}-${i}`}>
          <b>{tr("Hook proposé :")}{" "}{h.event}</b>
          <code className="mod-cmd">{h.command}</code>
          <span className="muted small">
            {h.tools?.length ? tr("Outils : {0}", h.tools.join(", ")) : tr("Démon d'outils")} <Info about={h.event}>{tr("Lancé dans le démon d'outils (réglage « outils » requis)")}{tr(". Pris en compte au redémarrage du serveur.")}</Info>
          </span>
          <button
            type="button"
            className={h.approved ? "btn ghost" : "btn"}
            onClick={() =>
              void modHook(name, i, !h.approved)
                .then((r) => (setNote(r.restart_required ? tr("Redémarrez le serveur pour appliquer.") : ""), done()))
                .catch(onError)
            }
          >
            {h.approved ? tr("Retirer ce hook") : tr("Ajouter ce hook")}
          </button>
        </div>
      ))}
      {note && <span className="muted small">{note}</span>}
    </div>
  );
}

const PLUGIN_STATE: Record<string, string> = { enabled: tr("activé"), disabled: tr("désactivé"), inactive: tr("inactif"), running: tr("activé"), loaded: tr("activé") };

export function PluginsTab() {
  const list = useLoad(plugins);
  const [err, setErr] = useState("");
  return (
    <div className="stack-lg">
      <Err text={err || list.err} />
      <section className="panel form">
        <div className="card-title">{tr("Plugins")} <Info about={tr("Plugins")}>{tr("Un plugin n'est jamais activé à l'installation. Son code ne tourne que dans le démon d'outils isolé.")}</Info></div>
        <ul className="rows">
          {(list.data ?? []).map((p) => {
            const on = p.runtime_status === "enabled" || p.runtime_status === "running" || p.runtime_status === "loaded";
            return (
              <li key={p.name}>
                <div className="row-main static">
                  <span>
                    <b>{p.name}</b> {p.version && <span className="muted small">v{p.version}</span>} <span className={`pill${on ? " scheduled" : ""}`}>{PLUGIN_STATE[p.runtime_status ?? ""] ?? p.runtime_status}</span>{(p.provides?.mod?.length ?? 0) > 0 && <> <span className="pill">{tr("mod :")}{" "}{p.provides?.mod?.map((k) => MOD_PART[k] ?? k).join(", ")}</span></>}
                  </span>
                  <span className="muted small">{p.description}</span>
                  {p.status_reason && <span className="muted small">{p.status_reason}</span>}
                </div>
                {!on && (p.provides?.mod?.length ?? 0) > 0 && (
                  <button className="btn ghost" title={tr("Applique le mod 30 s sans l'activer")} onClick={() => void pluginMod(p.name).then((v) => (setErr(""), startPreview(v))).catch((e) => setErr(errorText(e)))}>
                    {tr("Essayer 30 s")}
                  </button>
                )}
                {(p.provides?.mod ?? []).some((k) => k === "panels" || k === "hooks") && <ModDetails name={p.name} onError={(e) => setErr(errorText(e))} />}
                {(p.can_remove || p.can_force_remove) && (
                  <Menu
                    label={tr("Actions du plugin {0}", p.name)}
                    items={[
                      ...(p.can_remove
                        ? [{ label: tr("Désinstaller"), icon: "trash" as const, onSelect: () => void askConfirm({ title: tr("Désinstaller {0} ?", p.name), ok: tr("Désinstaller"), danger: true }).then((ok) => void (ok && pluginRemove(p.name).then(list.reload).catch((e) => setErr(errorText(e))))) }]
                        : []),
                      ...(p.can_force_remove
                        ? [{ label: tr("Supprimer définitivement"), icon: "trash" as const, danger: true, onSelect: () => void askConfirm({ title: tr("Supprimer définitivement {0} ?", p.name), help: tr("Efface le dossier, l'enregistrement d'installation, l'activation et les mentions dans config.yaml, même si la désinstallation échoue."), ok: tr("Supprimer définitivement"), danger: true }).then((ok) => void (ok && pluginRemove(p.name, true).then(list.reload).catch((e) => setErr(errorText(e))))) }]
                        : []),
                    ]}
                  />
                )}
                <Switch on={on} label={tr("Activer {0}", p.name)} onChange={(v) => void pluginEnable(p.name, v).then(() => (window.dispatchEvent(new Event(MODS_EVENT)), list.reload())).catch((e) => setErr(errorText(e)))} />
              </li>
            );
          })}
          {list.data?.length === 0 && <li className="muted pad">{tr("Aucun plugin installé.")}</li>}
        </ul>
      </section>
      <MarketplacePanel onInstalled={list.reload} installed={(list.data ?? []).map((p) => p.name).join(" ")} />
      <ThemePanel id="plugins" />
    </div>
  );
}
