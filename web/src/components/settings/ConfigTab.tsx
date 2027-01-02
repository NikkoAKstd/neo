"use client";

import { askConfirm } from "../Dialogs";
import { tr } from "@/lib/i18n";
import { Menu } from "../Menu";
import { RestartButton } from "./RestartButton";
import { ServerConfig } from "./ServerConfig";
import { useUnsaved } from "@/lib/useUnsaved";
import { useEffect, useRef, useState } from "react";
import { Err, useLoad } from "./common";
import { clearEnv, configDoc, envVars, putConfig, setEnv } from "@/lib/settings";
import { errorText } from "@/lib/rpc";
import { Info } from "../Info";
import { Markdown } from "../Markdown";
import { fenced } from "@/lib/fence";

/** À quoi sert une clé : le serveur le dit en anglais, l'interface dans la langue de la personne. */
function envHint(d = ""): string {
  const is = (re: RegExp) => re.exec(d)?.[1];
  const search = is(/^API key of the (.+) search provider$/);
  if (search) return search === "web" ? tr("Clé d'API du moteur de recherche web") : tr("Clé d'API du moteur de recherche {0}", search);
  const llm = is(/^API key of the (.+) provider$/);
  if (llm) return tr("Clé d'API du fournisseur {0}", llm);
  const oauth = is(/^OAuth client secret of the (.+) provider$/);
  if (oauth) return tr("Secret du client OAuth du fournisseur {0}", oauth);
  if (d === "xAI key of x_search") return tr("Clé xAI de la recherche sur X");
  if (d === "API key of Artificial Analysis") return tr("Clé d'Artificial Analysis (classement des modèles)");
  if (d === "API key of the HTTP memory service") return tr("Clé d'API du service de mémoire (HTTP)");
  return d;
}

export function ConfigTab() {
  const doc = useLoad(configDoc);
  const env = useLoad(envVars);
  const [text, setText] = useState("");
  const [saved, setSaved] = useState("");
  const savedText = useRef("");
  useUnsaved(text !== saved);
  const [vals, setVals] = useState<Record<string, string>>({});
  const [err, setErr] = useState("");
  const [note, setNote] = useState("");
  const [restart, setRestart] = useState(false);

  useEffect(() => {
    if (doc.data) {
      const t = JSON.stringify(doc.data, null, 2);
      // Une relecture (reconnexion) ne remplace pas ce qui est en cours de frappe.
      const before = savedText.current;
      setText((cur) => (cur === before ? t : cur));
      savedText.current = t;
      setSaved(t);
    }
  }, [doc.data]);

  const parsed = (() => {
    try {
      const v = JSON.parse(text) as unknown;
      return v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : null;
    } catch {
      return null;
    }
  })();

  return (
    <div className="stack-lg">
      <Err text={err || doc.err || env.err} />
      {note && (
        <div className="banner stuck" role="status">
          {note} {restart && <RestartButton />}
        </div>
      )}
      <section className="panel form">
        <div className="card-title">{tr("Clés d'API et secrets")} <Info about={tr("Clés d'API et secrets")}>{tr("Seuls les noms déclarés par")}{" "}<code>config.yaml</code>{" "}{tr("sont acceptés ; une valeur est écrite dans le coffre chiffré du serveur et n'est")}{" "}<b>{tr("jamais")}</b>{" "}{tr("relue ni affichée.")}</Info></div>
        <ul className="rows">
          {Object.entries(env.data ?? {}).map(([key, v]) => (
            <li key={key}>
              <div className="row-main static">
                <span>
                  <code>{key}</code> <span className={`pill ${v.is_set ? "scheduled" : "paused"}`}>{v.is_set ? tr("définie ({0})", v.source === "company" ? tr("coffre de l'entreprise") : v.source) : tr("non définie")}</span>
                </span>
                <span className="muted small">{envHint(v.description)}</span>
              </div>
              <input
                className="input narrow"
                type="password"
                autoComplete="off"
                placeholder={tr("Nouvelle valeur")}
                aria-label={tr("Valeur de {0}", key)}
                value={vals[key] ?? ""}
                onChange={(e) => setVals({ ...vals, [key]: e.target.value })}
              />
              <button
                className="btn"
                disabled={!vals[key]}
                onClick={() =>
                  setEnv(key, vals[key] ?? "")
                    .then(() => {
                      setVals({ ...vals, [key]: "" });
                      setErr("");
                      setRestart(!!v.restart_required);
                      setNote(v.restart_required ? tr("{0} enregistrée (redémarrage requis).", key) : tr("{0} enregistrée.", key));
                      env.reload();
                    })
                    .catch((e) => setErr(errorText(e)))
                }
              >
                {tr("Enregistrer")}
              </button>
              {v.source === "vault" && (
                <Menu
                  label={tr("Actions de la clé {0}", key)}
                  items={[
                    {
                      label: tr("Effacer la clé"),
                      icon: "trash",
                      danger: true,
                      onSelect: () =>
                        void askConfirm({ title: tr("Effacer la clé {0} ?", key), help: tr("Ce qui s'en sert cessera de fonctionner. Sa valeur n'est affichée nulle part : gardez-en une copie."), ok: tr("Effacer"), danger: true }).then(
                          (ok) => void (ok && clearEnv(key).then(env.reload).catch((e) => setErr(errorText(e)))),
                        ),
                    },
                  ]}
                />
              )}
            </li>
          ))}
        </ul>
      </section>
      <ServerConfig />
      <section className="panel form">
        <div className="card-title">{tr("Document de configuration de l'agent (JSON)")} <Info about={tr("Document de configuration de l'agent (JSON)")}>{tr("Réglages que l'app lit et écrit pour l'agent (fusionnés clé par clé ;")}{" "}<code>null</code>{" "}{tr("supprime une clé). Les réglages de sécurité (auth, outils, MCP, approbations) ne se changent que dans")}{" "}<code>config.yaml</code>{tr(", sur l'hôte.")}</Info></div>
        <textarea className="input editor" aria-label={tr("Document de configuration de l'agent (JSON)")} rows={14} spellCheck={false} value={text} onChange={(e) => setText(e.target.value)} />
        {text.trim() !== "" && (
          <details className="ab-preview">
            <summary className="small">{tr("Aperçu en couleurs")}</summary>
            <Markdown text={fenced(text, "json")} />
          </details>
        )}
        {!parsed && text && <div className="error small">{tr("JSON invalide (un objet est attendu).")}</div>}
        <div className="card-actions">
          <button
            className="btn primary"
            disabled={!parsed || text === saved}
            onClick={() =>
              parsed &&
              putConfig(parsed)
                .then(() => {
                  savedText.current = text;
                  setRestart(false);
                  setNote(tr("Configuration enregistrée."));
                  setErr("");
                  doc.reload();
                })
                .catch((e) => setErr(errorText(e)))
            }
          >
            {tr("Enregistrer")}
          </button>
          <button className="btn" disabled={text === saved} onClick={() => setText(saved)}>
            {tr("Annuler")}
          </button>
        </div>
      </section>
    </div>
  );
}
