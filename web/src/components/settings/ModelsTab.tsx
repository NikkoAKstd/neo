"use client";

import { askConfirm } from "../Dialogs";
import { intlLocale, tr } from "@/lib/i18n";
import { ThemePanel } from "./ConfigPanel";
import { useState, type FormEvent } from "react";
import { Err, reveal, useLoad } from "./common";
import { ProviderForm, ProviderList } from "./ProviderForm";
import { CapChips, ContextMeter, ModelCatalog, PriceLine } from "./ModelCatalog";
import { Icon } from "../Icon";
import { keyErrorText } from "../ProviderKey";
import { EffortBars } from "../EffortGauge";
import { effortRank, modelName, providerName, suits } from "@/lib/models";
import { ModelEdit } from "./ModelEdit";
import { auxiliary, clearEnv, deleteModel, envVars, modelInfo, modelOptions, putServerConfig, refreshModelData, refreshRanking, reloadModels, serverConfig, setEnv as setSecret, setModel, unsetServerConfig, type AuxTask, type ModelDetail, type ProviderOpt, type SpecialOutput } from "@/lib/settings";
import { RestartButton } from "./RestartButton";
import { VoicesCard } from "./VoicesCard";
import { OutputModelPicker } from "./OutputModelPicker";
import { Advanced } from "./Advanced";
import { errorText } from "@/lib/rpc";
import { byScore } from "@/lib/modelChoices";
import { Info } from "../Info";

/** Niveau d'effort le plus haut qu'un modèle accepte tel quel : sa liste déclarée, sinon « élevé ». */
function topEffort(d: ModelDetail): number {
  const ranks = (d.effort_levels ?? d.reasoning_levels ?? []).map(effortRank).filter((r) => r > 0);
  return ranks.length ? Math.max(...ranks) : effortRank("high");
}

const CAP_LABELS: Record<string, string> = {
  chat: tr("Conversation"),
  neo_tools: tr("Outils Neo"),
  approvals: tr("Approbations"),
  subagents: tr("Sous-agents"),
  fallbacks: tr("Secours"),
  routing: tr("Routage"),
  background: tr("Tâches planifiées / Kanban"),
  vision: tr("Images"),
  reasoning: tr("Raisonnement"),
};

/** Matrice de capacités : une pastille par fonction, grisée avec la raison quand Neo ne peut pas l'utiliser. */
function CapMatrix({ matrix }: { matrix?: ModelDetail["matrix"] }) {
  if (!matrix) return null;
  return (
    <ul className="cap-matrix" aria-label={tr("Capacités")}>
      {matrix.map((c) => (
        <li key={c.id} className={`badge${c.supported ? "" : " off"}`} title={c.supported ? tr("Pris en charge") : tr("Non disponible : {0}", c.reason ?? "")}>
          {CAP_LABELS[c.id] ?? c.id}
        </li>
      ))}
    </ul>
  );
}

function DeclaredModel({ d, provider, current, onUse, onRemove, onEdited }: { d: ModelDetail; provider?: string; current: boolean; onUse: () => void; onRemove?: () => void; onEdited?: (name: string) => void }) {
  const [editing, setEditing] = useState(false);
  // L'alias virtuel n'a ni fiche propre ni réglages : rien à utiliser, modifier ou retirer ici.
  if (d.auto_router) {
    return (
      <li className={`mdl-card${current ? " current" : ""}`}>
        <div className="mdl-card-main">
          <div className="mdl-card-title">
            <b>{d.alias}</b>
            <span className="badge">{tr("routage automatique")}</span>
          </div>
          <span className="muted small">{tr("Alias virtuel")} <Info about={d.alias}>{tr("Alias virtuel, pas un second modèle : « {0} » classe chaque message, puis le modèle du palier répond.", d.auto_router)}</Info></span>
        </div>
      </li>
    );
  }
  return (
    <li className={`mdl-card${current ? " current" : ""}`}>
      <div className="mdl-card-main">
        <div className="mdl-card-title">
          <b>{modelName(d)}</b>
          {provider && <span className="badge" title={tr("Provider")}>{provider}</span>}
          {d.score != null && <span className="badge" title={tr("Indice de capacité (0 à 100, Artificial Analysis) : les plus capables sont en haut des listes")}>{tr("capacité {0}", Math.round(d.score))}</span>}
          {d.alias === "default" && <span className="badge" title={tr("Le modèle principal de config.yaml (section llm)")}>{tr("principal")}</span>}
          {current && (
            <span className="badge">
              <Icon name="check" size={11} />{" "}{tr("en cours")}
            </span>
          )}
        </div>
        {(modelName(d) !== d.id || (d.label && d.label !== d.alias)) && (
          <code className="muted small">{modelName(d) !== d.id ? d.id : ""}{d.label && d.label !== d.alias ? `${modelName(d) !== d.id ? " · " : ""}${d.alias}` : ""}</code>
        )}
        <div className="mdl-facts">
          <ContextMeter tokens={d.context_window} />
          <PriceLine input={d.price_input} output={d.price_output} />
        </div>
        <CapMatrix matrix={d.matrix} />
        <CapChips vision={d.supports_vision} tools={d.supports_tools} reasoning={d.supports_reasoning} fast={d.fast} />
      </div>
      <div className="mdl-card-side">
        {d.supports_reasoning && (
          <span className="mdl-effort" title={tr("Effort accepté jusqu'à ce niveau ({0} sur 7)", topEffort(d))}>
            <EffortBars rank={topEffort(d)} />
          </span>
        )}
        <button type="button" className="btn" disabled={current} onClick={onUse} title={tr("Définir comme modèle principal de ce profil : celui des nouvelles conversations")}>
          {tr("Utiliser")}
        </button>
        {onEdited && (
          <button type="button" className="btn" aria-expanded={editing} onClick={() => setEditing((e) => !e)} title={tr("Changer le nom affiché, le contexte, les prix et les capacités")}>
            {tr("Modifier")}
          </button>
        )}
        {onRemove && !current && (
          <button type="button" className="btn" onClick={onRemove} title={tr("Retirer ce modèle de config.yaml")}>
            {tr("Retirer")}
          </button>
        )}
      </div>
      {editing && onEdited && (
        <ModelEdit
          d={d}
          onCancel={() => setEditing(false)}
          onDone={(name) => {
            setEditing(false);
            onEdited(name);
          }}
        />
      )}
    </li>
  );
}

/** Les familles d'usage sous lesquelles les modèles déclarés se rangent (la sortie que leur nom annonce). */
const FAMILIES_OF_MODELS: { id: string; title: string }[] = [
  { id: "text", title: tr("Texte") },
  { id: "image", title: tr("Génération d'images") },
  { id: "video", title: tr("Génération de vidéos") },
  { id: "audio", title: tr("Audio") },
  { id: "decisions", title: tr("Décisions") },
  { id: "other", title: tr("Autres (embeddings, reranking)") },
];
const familyOf = (d: ModelDetail): string => {
  switch (d.output ?? "chat") {
    case "chat":
      return "text";
    case "image":
    case "video":
    case "decisions":
      return d.output!;
    case "speech":
    case "transcription":
      return "audio";
    default:
      return "other";
  }
};

/** Ce qu'un usage attend du modèle : de chat, de chat qui lit les images, ou un modèle qui ne produit pas de texte. */
type Expect = "chat" | "vision" | "image" | "transcription" | "speech" | "video";
type Usage = { usage: string; label: string; hint: string; wired: boolean; expect: Expect; output?: SpecialOutput };

/** Tous les usages de `routing` (config.yaml) : le modèle déclaré de chacun. `wired` : une fonction du serveur le lit. */
const USAGES: Usage[] = [
  { usage: "default", label: tr("Par défaut"), hint: tr("Tout usage câblé (Kanban, cron, titres, compression…) sans route propre."), wired: true, expect: "chat" },
  { usage: "kanban", label: tr("Workers Kanban"), hint: tr("Modèle des tâches du Kanban (sinon : routage par défaut, puis modèle du profil)."), wired: true, expect: "chat" },
  { usage: "orchestrator", label: tr("Triage Kanban"), hint: tr("Préciser, découper, estimer, décrire une tâche."), wired: true, expect: "chat" },
  { usage: "cron", label: tr("Tâches planifiées"), hint: tr("Runs cron sans modèle propre."), wired: true, expect: "chat" },
  { usage: "delegation", label: tr("Sous-agents"), hint: tr("Modèle de delegate_task."), wired: true, expect: "chat" },
  { usage: "title", label: tr("Titres"), hint: tr("Titre automatique des conversations."), wired: true, expect: "chat" },
  { usage: "compression", label: tr("Compression"), hint: tr("Résumés de compression du contexte."), wired: true, expect: "chat" },
  { usage: "plan", label: tr("Mode plan"), hint: tr("Un modèle fort rédige le plan en lecture seule."), wired: false, expect: "chat" },
  { usage: "web_extract", label: tr("Résumé web"), hint: tr("Résumé du texte de web_extract."), wired: false, expect: "chat" },
  { usage: "session_search", label: tr("Recherche de sessions"), hint: tr("Résumé des résultats de session_search."), wired: false, expect: "chat" },
  { usage: "approval", label: tr("Approbation intelligente"), hint: tr("Tranche les approbations en mode intelligent."), wired: false, expect: "chat" },
  { usage: "mcp", label: tr("Échantillonnage MCP"), hint: tr("Répond quand un serveur MCP demande une génération."), wired: false, expect: "chat" },
  { usage: "vision", label: tr("Vision"), hint: tr("Outil vision_analyze."), wired: false, expect: "vision" },
  { usage: "image", label: tr("Génération d'images"), hint: tr("Outil image_generate."), wired: false, expect: "image", output: "image" },
  { usage: "video", label: tr("Génération de vidéos"), hint: tr("Outil video_generate."), wired: false, expect: "video", output: "video" },
  { usage: "voice", label: tr("Dictée"), hint: tr("Transcription de la voix en texte."), wired: false, expect: "transcription", output: "transcription" },
  { usage: "speech", label: tr("Synthèse vocale"), hint: tr("Lecture à voix haute."), wired: false, expect: "speech", output: "speech" },
];

/** La tâche auxiliaire que chaque usage de routage recouvre (la même table que `usage_of_task` côté serveur). */
const TASK_USAGE: Record<string, string> = { title_generation: "title", compression: "compression", vision: "vision", session_search: "session_search", skills_hub: "skills", mcp: "mcp", approval: "approval", voice_chat: "voice" };

/** D'où vient le modèle qui répond : le mot du serveur, en clair. */
const sourceLabel = (s: string) =>
  ({
    explicit: tr("réglage explicite"),
    slot: tr("emplacement dédié"),
    routing: tr("routage par usage"),
    routing_default: tr("routage par défaut"),
    object: tr("réglage de l'objet"),
    profile_default: tr("modèle du profil"),
    default: tr("modèle par défaut"),
    allowed_first: tr("premier modèle autorisé"),
  } as Record<string, string>)[s] ?? s;

/** Les familles de modèles que le routage demande : un titre, ce qu'on attend, et les usages concernés. */
const FAMILIES: { id: string; title: string; expects: string; usages: string[] }[] = [
  { id: "text", title: tr("Texte"), expects: tr("Un modèle de chat (texte vers texte)."), usages: ["default", "kanban", "orchestrator", "cron", "delegation", "title", "compression", "plan", "web_extract", "session_search", "approval", "mcp"] },
  { id: "vision", title: tr("Vision"), expects: tr("Un modèle de chat qui lit les images (image vers texte)."), usages: ["vision"] },
  { id: "image", title: tr("Génération d'images"), expects: tr("Un modèle qui produit des images (texte vers image), pas un modèle de chat."), usages: ["image"] },
  { id: "video", title: tr("Génération de vidéos"), expects: tr("Un modèle qui produit des vidéos (texte vers vidéo), pas un modèle de chat."), usages: ["video"] },
  { id: "audio", title: tr("Audio"), expects: tr("La dictée attend un modèle de transcription (audio vers texte), la lecture à voix haute un modèle de synthèse vocale (texte vers audio)."), usages: ["voice", "speech"] },
];

/** `routing.<usage>` de config.yaml : un modèle déclaré par usage, par famille de modèle (administrateur ; redémarrage pour prendre effet). */
function RoutingPanel({ models, current, onChanged, providers, tasks }: { models: ModelDetail[]; current: Record<string, string>; onChanged: () => void; providers: ProviderOpt[]; tasks: AuxTask[] }) {
  const [err, setErr] = useState("");
  const [restart, setRestart] = useState(false);
  const [saved, setSaved] = useState("");
  const change = (usage: string, alias: string) =>
    (alias ? putServerConfig(`routing.${usage}`, alias) : unsetServerConfig(`routing.${usage}`))
      .then((r) => {
        setErr("");
        setSaved(alias ? tr("Enregistré : {0} → {1}.", USAGES.find((u) => u.usage === usage)?.label ?? usage, alias) : tr("Route retirée : {0}.", USAGES.find((u) => u.usage === usage)?.label ?? usage));
        if (r.restart_required) setRestart(true);
        onChanged();
      })
      .catch((e) => setErr(errorText(e)));
  const line = (r: Usage) => {
    const value = current[r.usage] ?? "";
    const fit = byScore(models.filter((m) => suits(m, r.expect)), (m) => m.score);
    const rest = byScore(models.filter((m) => !suits(m, r.expect)), (m) => m.score);
    const known = models.some((m) => m.alias === value);
    // Le modèle qui répondra vraiment : le serveur le résout (réglage explicite, route, défaut) et dit d'où il vient.
    const eff = tasks.find((t) => TASK_USAGE[t.task] === r.usage)?.effective;
    return (
      <li key={r.usage} className="route-row">
        <div className="row-main static">
          <span title={r.usage}>{r.label} {r.hint && <Info about={r.label}>{r.hint}</Info>}</span>
          {eff && <span className="muted small route-eff">{tr("Répond :")}{" "}<b>{eff.model}</b>{" "}({sourceLabel(eff.source)})</span>}
          {fit.length === 0 && r.expect !== "chat" && <span className="muted small">{tr("Aucun modèle déclaré ne convient.")}</span>}
        </div>
        <div className="mdl-route-ctl">
          {r.output && <OutputModelPicker providers={providers} output={r.output} ariaLabel={tr("Catalogue : {0}", r.label)} current={value} onChosen={(alias) => void change(r.usage, alias)} />}
          <select className="input narrow" aria-label={tr("Modèle pour {0}", r.label)} value={value} onChange={(e) => void change(r.usage, e.target.value)}>
            <option value="">{tr("(aucun)")}</option>
            {value && !known && <option value={value}>{value}</option>}
            {fit.length > 0 && rest.length > 0 ? (
              <>
                <optgroup label={tr("Adaptés à cet usage")}>{fit.map((m) => <option key={m.alias} value={m.alias}>{modelName(m)}</option>)}</optgroup>
                <optgroup label={tr("Autres modèles")}>{rest.map((m) => <option key={m.alias} value={m.alias}>{modelName(m)}</option>)}</optgroup>
              </>
            ) : (
              models.map((m) => <option key={m.alias} value={m.alias}>{modelName(m)}</option>)
            )}
          </select>
        </div>
      </li>
    );
  };
  // Dans « Texte », les usages « seulement si réglé » sont derrière « Avancé », sauf ceux déjà réglés ; les autres familles sont courtes.
  const standard = (r: Usage) => r.wired || !!current[r.usage] || r.expect !== "chat";
  return (
    <section className="panel form">
      <div className="card-title">{tr("Routage par usage")} <Info about={tr("Routage par usage")}>{tr("Le modèle de chaque usage, écrit dans")}{" "}<code>routing</code>{" "}{tr("de config.yaml. Sans route : l'ordre de résolution habituel (route par défaut, puis modèle du profil). Un worker Kanban qui échoue en 403 : choisissez ici un modèle que votre clé peut utiliser.")}{" "}{tr("Embeddings, reranking : aucun usage de Neo n'attend encore ces modèles (ils se déclarent depuis le catalogue, sans réglage ici).")}</Info></div>
      <Err text={err} />
      {restart && (
        <div className="banner sticky-note">
          {tr("Modification enregistrée, redémarrage requis.")}{" "}<RestartButton />
        </div>
      )}
      <p className="muted small route-status" role="status" aria-live="polite">{saved}</p>
      {FAMILIES.map((f) => {
        const us = f.usages.map((u) => USAGES.find((x) => x.usage === u)!);
        const hidden = us.filter((r) => !standard(r));
        return (
          <div key={f.id} className="route-family">
            <h4 aria-level={3}>{f.title} <Info about={f.title}>{f.expects}{f.id !== "text" && " " + tr("Sans modèle réglé, cet usage reste inactif.")}</Info></h4>
            <ul className="rows">{us.filter(standard).map(line)}</ul>
            <Advanced count={hidden.length}>
              <ul className="rows">{hidden.map(line)}</ul>
            </Advanced>
          </div>
        );
      })}
    </section>
  );
}

/**
 * Le classement des modèles par capacité : les listes (conversation, usages) mettent en haut les plus capables.
 * Source : Artificial Analysis, lue avec la clé collée ici (palier gratuit) ; sans clé, la table intégrée.
 */
function RankingCard({ ranking, onSaved }: { ranking?: { source: string; fetched_at: number }; onSaved: () => void }) {
  const cfg = useLoad(serverConfig);
  const env = useLoad(envVars);
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState("");
  const [err, setErr] = useState("");
  const [restart, setRestart] = useState(false);
  const val = (k: string) => cfg.data?.settings[k]?.value;
  const keyVar = typeof val("model_ranking.api_key_env") === "string" ? (val("model_ranking.api_key_env") as string) : "";
  const hours = typeof val("model_ranking.refresh_hours") === "number" ? (val("model_ranking.refresh_hours") as number) : 24;
  const save = (k: string, v: unknown) =>
    putServerConfig(k, v)
      .then((r) => {
        setErr("");
        if (r.restart_required) setRestart(true);
        cfg.reload();
        onSaved();
      })
      .catch((e) => setErr(errorText(e)));
  const secret = keyVar || "ARTIFICIAL_ANALYSIS_API_KEY";
  const row = env.data?.[secret];
  const storeKey = async (e: FormEvent) => {
    e.preventDefault();
    if (!key.trim() || busy) return;
    setBusy(true);
    setErr("");
    setNote("");
    try {
      // Une configuration qui a vidé ce nom refuse la clé : on le remet d'abord.
      if (!keyVar && (await putServerConfig("model_ranking.api_key_env", secret)).restart_required) setRestart(true);
      const put = await setSecret(secret, key.trim());
      setKey("");
      const r = await refreshRanking();
      if (r.ok) setNote(tr("Clé enregistrée : le classement est lu."));
      else if (put.shadowed_by_env) setErr(tr("Clé enregistrée, mais le serveur utilise celle de son fichier .env ({0}), qui passe avant.", secret));
      else if (/ 40[13]\b/.test(r.detail ?? "")) setErr(tr("Clé enregistrée, mais Artificial Analysis la refuse. Vérifiez-la et collez-la de nouveau."));
      else setErr(tr("Clé enregistrée, mais la lecture du classement a échoué : {0}", r.detail ?? ""));
    } catch (x) {
      setErr(keyErrorText(x, secret));
    } finally {
      setBusy(false);
      env.reload();
      cfg.reload();
      onSaved();
    }
  };
  const forget = () =>
    void askConfirm({ title: tr("Effacer la clé {0} ?", "Artificial Analysis"), help: tr("Le classement garde sa dernière lecture, puis n'est plus mis à jour."), ok: tr("Effacer"), danger: true }).then(
      (ok) => void (ok && clearEnv(secret).then(() => { setNote(""); setErr(""); env.reload(); }).catch((x) => setErr(errorText(x)))),
    );
  return (
    <section className="panel form">
      <div className="card-title">{tr("Classement par capacité")} <Info about={tr("Classement par capacité")}>{tr("Les listes de modèles mettent en haut les plus capables, d'après l'indice d'intelligence d'")}
        <a href="https://artificialanalysis.ai" target="_blank" rel="noreferrer">Artificial Analysis</a>
        {tr(". Une clé d'API gratuite suffit ; sans clé, une table intégrée sert de repli.")}{" "}{tr("La clé va dans le coffre chiffré du serveur et n'est jamais réaffichée.")}</Info></div>
      <p className="muted small">
        {ranking?.source === "artificial_analysis"
          ? tr("Source : Artificial Analysis, lu le {0}.", new Date(ranking.fetched_at * 1000).toLocaleString(intlLocale()))
          : tr("Source : table intégrée (aucune lecture d'Artificial Analysis).")}
      </p>
      <div>
        <span className="form-label">{tr("Clé d'API d'Artificial Analysis")}</span>{" "}
        {row && <span className={`pill ${row.is_set ? "scheduled" : "paused"}`}>{row.is_set ? tr("enregistrée") : tr("aucune clé")}</span>}
      </div>
      <form className="key-form" onSubmit={(e) => void storeKey(e)}>
        <input className="input mono" type="password" autoComplete="off" value={key} placeholder={row?.is_set ? tr("Coller une nouvelle clé pour la remplacer") : tr("Coller la clé")} aria-label={tr("Clé d'API d'Artificial Analysis")} onChange={(e) => setKey(e.target.value)} />
        <button type="submit" className="btn primary" disabled={busy || !key.trim() || !cfg.data}>{busy ? tr("Essai…") : tr("Enregistrer la clé")}</button>
        {row?.source === "vault" && <button type="button" className="btn" disabled={busy} onClick={forget}>{tr("Effacer la clé")}</button>}
      </form>
      {note && <p className="small" role="status">{note}</p>}
      <div>
        <label>
          <span className="form-label">{tr("Relire le classement")}</span>
          <select className="input" aria-label={tr("Fréquence de lecture du classement")} value={hours} onChange={(e) => void save("model_ranking.refresh_hours", Number(e.target.value))}>
            {[6, 12, 24, 48, 168].map((h) => <option key={h} value={h}>{h === 168 ? tr("toutes les semaines") : tr("toutes les {0} h", h)}</option>)}
          </select>
        </label>
      </div>
      <Err text={err || cfg.err} />
      {restart && (
        <div className="banner sticky-note">
          {tr("Modification enregistrée, redémarrage requis.")}{" "}<RestartButton />
        </div>
      )}
    </section>
  );
}

/** Les fiches des modèles : celles de cette version de Neo, ou de plus récentes, téléchargées d'un clic. */
function ModelDataCard({ data, onSaved }: { data?: { fetched_at: number; models: number } | null; onSaved: () => void }) {
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const update = async () => {
    setBusy(true);
    setErr("");
    try {
      const r = await refreshModelData();
      if (r.ok) onSaved();
      else setErr(tr("La lecture de models.dev a échoué : {0}", r.detail ?? ""));
    } catch (e) {
      setErr(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="panel form">
      <div className="card-title">
        {tr("Fiches des modèles")}{" "}
        <Info about={tr("Fiches des modèles")}>
          {tr("Niveaux d'effort, prix, contexte et vision des modèles sortis après cette version de Neo, d'après")}{" "}
          <a href="https://models.dev" target="_blank" rel="noreferrer">models.dev</a>.{" "}
          {tr("Neo ne les télécharge que si vous le demandez ; config.yaml l'emporte toujours.")}
        </Info>
      </div>
      <p className="muted small" role="status">
        {data ? tr("{0} modèles, lus le {1}.", data.models.toLocaleString(intlLocale()), new Date(data.fetched_at * 1000).toLocaleDateString(intlLocale())) : tr("Celles de cette version de Neo.")}
      </p>
      <div className="row-actions">
        <button type="button" className="btn" disabled={busy} onClick={() => void update()}>
          <Icon name="refresh" size={15} />{" "}{busy ? tr("Lecture…") : tr("Mettre à jour")}
        </button>
      </div>
      <Err text={err} />
    </section>
  );
}

/** `default_model` : le modèle déclaré que prend une nouvelle conversation, choisi dans la liste des modèles de texte. */
function NewChatModel({ models, onSaved }: { models: ModelDetail[]; onSaved: () => void }) {
  const cfg = useLoad(serverConfig);
  const [err, setErr] = useState("");
  const [restart, setRestart] = useState(false);
  const value = typeof cfg.data?.settings["default_model"]?.value === "string" ? (cfg.data.settings["default_model"].value as string) : "";
  const chat = byScore(models.filter((m) => suits(m, "chat")), (m) => m.score);
  const change = (alias: string) =>
    (alias ? putServerConfig("default_model", alias) : unsetServerConfig("default_model"))
      .then((r) => {
        setErr("");
        if (r.restart_required) setRestart(true);
        cfg.reload();
        onSaved();
      })
      .catch((e) => setErr(errorText(e)));
  return (
    <div className="stack-sm">
      <label>
        <span className="form-label">{tr("Modèle d'une nouvelle conversation")}</span>
        <select className="input" aria-label={tr("Modèle des nouvelles conversations")} value={value} onChange={(e) => void change(e.target.value)}>
          <option value="">{tr("(le premier modèle déclaré)")}</option>
          {value && !chat.some((m) => m.alias === value) && <option value={value}>{value}</option>}
          {chat.map((m) => <option key={m.alias} value={m.alias}>{modelName(m)}</option>)}
        </select>
      </label>
      <Err text={err || cfg.err} />
      {restart && (
        <div className="banner sticky-note">
          {tr("Modification enregistrée, redémarrage requis.")}{" "}<RestartButton />
        </div>
      )}
    </div>
  );
}

export function ModelsTab() {
  const info = useLoad(modelInfo);
  const opts = useLoad(modelOptions);
  const aux = useLoad(auxiliary);
  const [err, setErr] = useState("");
  const [note, setNote] = useState("");
  const [adding, setAdding] = useState(false);
  const [addingProvider, setAddingProvider] = useState(false);
  const [providersKey, setProvidersKey] = useState(0);
  const providers = opts.data?.providers ?? [];
  const all = providers.flatMap((p) => p.models.map((m) => ({ key: `${p.slug}\u0000${m}`, provider: p.slug, model: m, label: `${m} (${providerName(p, providers)})` })));

  const save = (b: Parameters<typeof setModel>[0]) =>
    setModel(b)
      .then(() => {
        setNote(tr("Enregistré."));
        setErr("");
        info.reload();
        aux.reload();
        opts.reload();
      })
      .catch((e) => setErr(errorText(e)));

  const pick = (v: string, task?: string) => {
    if (!v) return;
    const [provider, model] = v.split("\u0000");
    if (provider && model) void save({ provider, model, scope: task ? "auxiliary" : "main", task });
  };

  return (
    <div className="stack-lg">
      <Err text={err || info.err || opts.err || aux.err} />
      {note && (
        <div className="banner stuck" role="status">
          {note}
        </div>
      )}
      <section className="panel form">
        <div className="card-title">{tr("Modèle des nouvelles conversations")}</div>
        {info.data && (
          <div className="muted small">
            <b>{info.data.model}</b> ({providers.find((p) => p.slug === info.data?.provider)?.name ?? info.data.provider}{tr(") · contexte")}{" "}{info.data.effective_context_length.toLocaleString(intlLocale())}{" "}{tr("jetons ·")}{" "}
            {info.data.capabilities.supports_tools ? tr("outils") : tr("sans outils")}
            {info.data.capabilities.supports_vision ? tr(" · vision") : ""}
            {info.data.capabilities.supports_reasoning ? tr(" · raisonnement") : ""}
          </div>
        )}
        <NewChatModel models={providers.flatMap((p) => p.model_details ?? [])} onSaved={() => { info.reload(); opts.reload(); }} />
        <div className="card-actions">
          <button
            type="button"
            className="btn"
            title={tr("Relit config.yaml (après une édition à la main) sans redémarrer le serveur")}
            onClick={() =>
              reloadModels()
                .then(() => {
                  setNote(tr("config.yaml relu : providers et modèles appliqués."));
                  info.reload();
                })
                .catch((e) => setNote(errorText(e)))
            }
          >
            {tr("Recharger config.yaml")}
          </button>
        </div>
      </section>

      <section className="stack-sm">
        <div className="page-head">
          <div>
            <h3 className="mdl-h" aria-level={2}>{tr("Fournisseurs")} <Info about={tr("Fournisseurs")}>{tr("Les services qui hébergent les modèles. Un seul est celui par défaut : celui des modèles qui n'en précisent pas.")}</Info></h3>
          </div>
          <div className="card-actions">
            <button type="button" className="btn" aria-expanded={addingProvider} onClick={() => setAddingProvider((a) => !a)}>
              <Icon name={addingProvider ? "close" : "plus"} size={15} />
              {addingProvider ? tr("Fermer") : tr("Ajouter un fournisseur")}
            </button>
          </div>
        </div>
        {addingProvider && (
          <div className="panel mdl-add" ref={reveal}>
            <div className="card-title">{tr("Ajouter un fournisseur")} <Info about={tr("Ajouter un fournisseur")}>{tr("OAuth, passerelle (en-têtes) ou clé d'API. Les secrets vont dans")}{" "}<code>.env</code>{tr(", pas dans la configuration ; il est utilisable tout de suite, sans redémarrage.")}</Info></div>
            <ProviderForm
              onSaved={() => {
                setProvidersKey((n) => n + 1);
                opts.reload();
              }}
            />
          </div>
        )}
        <ProviderList key={providersKey} counts={Object.fromEntries(providers.map((p) => [p.slug, p.model_details?.length ?? 0]))} onChanged={() => opts.reload()} />
      </section>

      <section className="stack-sm">
        <div className="page-head">
          <div>
            <h3 className="mdl-h" aria-level={2}>{tr("Modèles déclarés, par usage")} <Info about={tr("Modèles déclarés, par usage")}>{tr("Contexte, prix et capacités tels que la configuration les déclare.")}</Info></h3>
          </div>
          <div className="card-actions">
            <button type="button" className="btn" aria-expanded={adding} onClick={() => setAdding((a) => !a)}>
              <Icon name={adding ? "close" : "plus"} size={15} />
              {adding ? tr("Fermer") : tr("Ajouter un modèle")}
            </button>
          </div>
        </div>
        {adding && (
          <div className="panel mdl-add" ref={reveal}>
            <div className="card-title">{tr("Ajouter un modèle depuis un provider")} <Info about={tr("Ajouter un modèle depuis un provider")}>{tr("La liste est lue chez le provider déjà déclaré, avec sa clé ; le modèle choisi est écrit dans")}{" "}<code>config.yaml</code>{" "}{tr("(l'ancien fichier est gardé en")}{" "}<code>config.yaml.bak</code>).</Info></div>
            <ModelCatalog
              providers={providers}
              onAdded={(alias) => {
                setNote(tr("Modèle ajouté sous l'alias « {0} ». Il est utilisable tout de suite.", alias));
                opts.reload();
              }}
            />
          </div>
        )}
        {FAMILIES_OF_MODELS.map((f) => {
          const rows = providers.flatMap((p) => (p.model_details ?? []).map((d, i, all) => ({ p, d, i, all }))).filter((r) => familyOf(r.d) === f.id);
          rows.splice(0, rows.length, ...byScore(rows, (r) => r.d.score));
          if (rows.length === 0) return null;
          return (
            <div key={f.id} className="mdl-group">
              <div className="mdl-group-head">
                <span>{f.title}</span>
                <span className="muted small">{rows.length}</span>
              </div>
              <ul className="mdl-cards">
                {rows.map(({ p, d, i, all }) => (
                  <DeclaredModel key={`${p.slug}/${d.alias}`} provider={p.name} d={d} current={p.is_current && d.id === opts.data?.model && all.findIndex((x) => x.id === d.id) === i} onUse={() => pick(`${p.slug}\u0000${d.id}`)} onEdited={d.alias === "default" ? undefined : (name) => { setNote(tr("Modèle « {0} » modifié.", name)); opts.reload(); }} onRemove={d.alias === "default" ? undefined : async () => { if (!(await askConfirm({ title: tr("Retirer le modèle « {0} » ?", d.alias), help: tr("Il disparaît de la liste des modèles et de config.yaml."), ok: tr("Retirer"), danger: true }))) return; deleteModel(d.alias).then(() => { setNote(tr("Modèle « {0} » retiré.", d.alias)); opts.reload(); }).catch((e) => setErr(errorText(e))); }} />
                ))}
              </ul>
            </div>
          );
        })}
        {providers.length === 0 && opts.data && <p className="muted">{tr("Aucun modèle déclaré.")}</p>}
      </section>

      {/* Ce qu'on règle rarement : les fournisseurs et les modèles ci-dessus suffisent pour commencer. */}
      <Advanced>
      <RankingCard ranking={opts.data?.ranking} onSaved={() => opts.reload()} />

      {opts.data && <ModelDataCard data={opts.data.model_data} onSaved={() => opts.reload()} />}

      <RoutingPanel tasks={aux.data?.tasks ?? []} models={providers.flatMap((p) => p.model_details ?? [])} current={aux.data?.routing ?? {}} onChanged={() => { aux.reload(); opts.reload(); }} providers={providers} />

      <Advanced count={(aux.data?.tasks ?? []).length} label={tr("Réglages explicites par tâche")}>
      <section className="panel form">
        <div className="card-title">{tr("Réglages explicites par tâche")} <Info about={tr("Réglages explicites par tâche")}>{tr("Un réglage ici prend le pas sur le routage par usage ci-dessus, pour la tâche concernée seulement. « auto » : on suit le routage, puis le modèle principal.")}</Info></div>
        <ul className="rows">
          {(aux.data?.tasks ?? []).map((t) => (
            <li key={t.task}>
              <div className="row-main static">
                <span>{t.label}</span>
                <span className="muted small">
                  {tr("actuel :")}{" "}{t.model || "auto"} → {t.effective.model} ({sourceLabel(t.effective.source)})
                </span>
              </div>
              <select className="input narrow" aria-label={tr("Modèle pour {0}", t.label)} value="" onChange={(e) => pick(e.target.value, t.task)}>
                <option value="">{tr("Changer…")}</option>
                {all.map((m) => (
                  <option key={m.key} value={m.key}>
                    {m.label}
                  </option>
                ))}
              </select>
            </li>
          ))}
        </ul>
      </section>
      </Advanced>
      <VoicesCard />
      <ThemePanel id="models" />
      </Advanced>
    </div>
  );
}
