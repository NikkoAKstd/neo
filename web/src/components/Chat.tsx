"use client";

import { agentName } from "@/lib/agentName";
import { useRatings } from "@/lib/ratings";
import { RateAnswer } from "./RateAnswer";
import { evalCase } from "@/lib/evalCase";
import { hasUnsaved } from "@/lib/unsaved";
import { copyText } from "@/lib/clipboard";
import { tr } from "@/lib/i18n";
import Link from "next/link";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ApprovalView, ClarifyView } from "./Cards";
import { PlanReviewView } from "./PlanReview";
import { SessionChanges } from "./SessionChanges";
import { CodeBar } from "./CodeBar";
import { CodeHome, CodePicks, useCodeStatus } from "./CodeStart";
import { codeText, draftReady } from "@/lib/code";
import { useSurface, type Surface } from "@/lib/surface";
import { fileOfLink, isPdf, openPdf } from "@/lib/documents";
import { downloadFile } from "@/lib/files";
import { FileLinks, Markdown } from "./Markdown";
import { Sidebar } from "./Sidebar";
import { ToolGroup, ToolView } from "./ToolView";
import { SubagentBar, SubagentsPanel } from "./Subagents";
import { useReasoning, withoutReasoning, type Reasoning } from "@/lib/reasoning";
import { groupItems } from "@/lib/toolgroups";
import { fmtDuration } from "@/lib/duration";
import { useSuggestions } from "@/lib/useSuggestions";
import { useDraft } from "@/lib/useDraft";
import { QueueBar } from "./QueueBar";
import { WorkflowPanel } from "./Workflows";
import { RunRecovery } from "./RunRecovery";
import { TurnSummary } from "./TurnSummary";
import { FindBar } from "./FindBar";
import { TurnMap } from "./TurnMap";
import { PinsMenu } from "./PinsMenu";
import { AttachStrip } from "./AttachStrip";
import { MentionMenu } from "./MentionMenu";
import { applyMention, candidates, mentionAt, type Mention } from "@/lib/mention";
import { useDialogs } from "./Dialogs";
import { SlashMenu } from "./SlashMenu";
import { catalogCommands, nativeCommands, parseSlash, parseSwitch, slashAt, slashCandidates, type CommandCatalog, type SlashCommand } from "@/lib/slash";
import { SessionTabs } from "./SessionTabs";
import { DictateButton } from "./DictateButton";
import { PlanBar, PlanCard } from "./PlanView";
import { ArtifactCard, ArtifactPanel, leaveArtifact } from "./Artifacts";
import { ARTIFACT_TOOL, ARTIFACT_TOOLS, OPEN_ARTIFACT_EVENT, parseToolResult } from "@/lib/artifacts";
import { planOf, TODO_TOOL, type Step } from "@/lib/plan";
import { ProfileSwitch, ProjectSwitch } from "./ProfileSwitch";
import { AgentAvatar } from "./AgentAvatar";
import { isManaged, projectCwd, projectDraft, projectTree, type Project } from "@/lib/projects";
import { useProfiles } from "@/lib/useProfiles";
import { IMAGE_TYPES } from "@/lib/attach";
import { useAttachments } from "@/lib/useAttachments";
import { composeMessage, splitAttachments } from "@/lib/attach";
import { LAYOUT_EVENT, applyReading, currentReading } from "@/lib/layout";
import { isPinned, loadPins, savePins, togglePin, type Pin } from "@/lib/pins";
import { FIND_EVENT } from "./CommandPalette";
import { useTurnChanges } from "@/lib/useTurnChanges";
import { NOTHING, QUEUE_MAX, drain, enqueue, move as moveQ, patchWaiting, promote, remove as removeQ, type Queued, type Waiting } from "@/lib/queue";
import { draftKey } from "@/lib/drafts";
import { isCronReport, type Item } from "@/lib/conversation";
import { onTheirComputer, type ScreenApp } from "@/lib/screen";
import { codeNotice } from "@/lib/code";
import { interviewAnswers, interviewResult, isInterviewCall } from "@/lib/interviews";
import { InterviewCard } from "./InterviewCard";
import { speak } from "@/lib/audio";
import { canTalk, voiceConfig } from "@/lib/voiceTalk";
import { errorText, rpc } from "@/lib/rpc";
import { exportSession, listSessions, sessionLabel } from "@/lib/sessions";
import { modelOptions, type ProviderOpt } from "@/lib/settings";
import { byScore, chatChoices } from "@/lib/modelChoices";
import { ScreenPanel } from "./ScreenPanel";
import { WorkspacePanel } from "./WorkspacePanel";
import { EffortGauge } from "./EffortGauge";
import { FanBurst, FanPanel, FanToggle, useFanLimits, type FanTail } from "./FanOut";
import { FAN_COMMAND, FAN_NAME, mentionsFan } from "@/lib/fanOut";
import { APPROVAL_HELP, APPROVAL_LEVELS, BarSelect, SettingsMenu, PlusItem, PlusMenu, PlusRow, SPEEDS } from "./ComposerControls";
import { ContextGauge } from "./ContextGauge";
import { SessionCost } from "./SessionCost";
import { FILES_EVENT } from "./CommandPalette";
import { useModelDetail } from "@/lib/useModelDetail";
import { effortLabel, effortSteps, nearestEffort, providerName } from "@/lib/models";
import { Icon, Mascot } from "./Icon";
import { Menu } from "./Menu";
import { useConv, useConvState } from "@/lib/useConversation";
import { useTouch } from "@/lib/useMobile";
import { sendsOnEnter } from "@/lib/enter";
import { isRefused } from "@/lib/reconnect";
import { MissingKeyNotice, lockedProvider } from "./ProviderKey";
import { Info } from "./Info";
import { UserBubble } from "./UserBubble";
import { ShareDialog } from "./ShareDialog";
import { VoiceChat } from "./VoiceChat";
import { setVoiceAgent } from "@/lib/voiceAgent";
import { CompareBar, ComparePanel } from "./Compare";
import { COMPARE_MIN, comparable, firstPicks, lastPicks, rememberPicks } from "@/lib/compare";


/** Nom du modèle sans préfixe de fournisseur (« openrouter/gpt-x » → « gpt-x »). */
function shortModel(model: string, providers: ProviderOpt[]): string {
  // L'alias du routage automatique : « Auto », pas le nom du modèle dont il copie la fiche.
  for (const p of providers) {
    const auto = p.model_details?.find((d) => d.alias === model && d.auto_router);
    if (auto) return auto.label?.trim() || tr("Auto");
  }
  // Le nom que montre la liste des modèles (celui choisi dans Réglages > Modèles, sinon l'identifiant) : le même avant et
  // après l'ouverture de la conversation, que le serveur donne l'alias ou l'identifiant.
  for (const p of providers) {
    const d = p.model_details?.find((x) => x.id === model && x.label?.trim()) ?? p.model_details?.find((x) => x.alias === model);
    if (d) return d.label?.trim() || shortModel(d.id, providers.map((x) => ({ ...x, model_details: [] })));
  }
  for (const p of providers) {
    for (const sep of [":", "/"]) {
      if (model.startsWith(`${p.slug}${sep}`)) return model.slice(p.slug.length + 1);
    }
  }
  return model;
}

/** Providers (et leurs modèles) du profil : alimentent la liste du sélecteur et le libellé de la pastille. */
function useProviders(profile?: string, version = 0): ProviderOpt[] {
  const [providers, setProviders] = useState<ProviderOpt[]>([]);
  useEffect(() => {
    let live = true;
    modelOptions(profile)
      .then((r) => live && setProviders(r.providers.filter((p) => p.models.length > 0)))
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [profile, version]);
  return providers;
}

/** Liste des modèles (dans le menu de la pastille) : les fournisseurs ne servent qu'à grouper. */
function ModelPicker({ model, providers, disabled, onChange }: {
  model: string;
  providers: ProviderOpt[];
  /** Verrouille le sélecteur (tour en cours, ou modèle encore inconnu de la session ouverte). */
  disabled?: boolean;
  onChange: (model: string) => void;
}) {
  // Une seule liste, du modèle le plus capable au moins capable (Artificial Analysis) : « Auto » en tête, puis les
  // modèles non classés. Le fournisseur n'est rappelé que lorsqu'il y en a plusieurs.
  const all = providers.flatMap((p) => chatChoices(p).map((c) => ({ p, c })));
  const several = new Set(all.map((x) => x.p.slug)).size > 1;
  const sorted = [...all.filter((x) => x.c.auto), ...byScore(all.filter((x) => !x.c.auto), (x) => x.c.score)];
  const known = sorted.some((x) => x.c.value === model);
  return (
    <span className="bar-select-wrap">
      <select className="bar-select" value={model} disabled={disabled} aria-label={tr("Modèle")} title={tr("Modèle de cette conversation (du plus au moins capable)")} onChange={(e) => onChange(e.target.value)}>
        {!known && <option value={model}>{shortModel(model, providers) || "—"}</option>}
        {sorted.map(({ p, c }) => (
          <option key={`${p.slug}/${c.value}`} value={c.value}>
            {c.label}{several ? ` · ${providerName(p, providers)}` : ""}
          </option>
        ))}
      </select>
      <Icon name="chevronDown" size={13} />
    </span>
  );
}

function SpeakButton({ text }: { text: string }) {
  const [state, setState] = useState<"idle" | "loading" | "playing">("idle");
  const [err, setErr] = useState("");
  const stop = useRef<(() => void) | null>(null);
  const click = async () => {
    if (state === "playing") {
      stop.current?.();
      setState("idle");
      return;
    }
    setErr("");
    setState("loading");
    try {
      const p = await speak(text);
      stop.current = p.stop;
      setState("playing");
      await p.done;
    } catch (e) {
      setErr(errorText(e));
    } finally {
      setState("idle");
    }
  };
  return (
    <span className="speak">
      <button className="icon-btn" type="button" aria-label={state === "playing" ? tr("Arrêter la lecture") : tr("Lire à voix haute")} title={tr("Lire à voix haute")} disabled={state === "loading"} onClick={() => void click()}>
        <Icon name={state === "playing" ? "stop" : "speaker"} size={15} />
      </button>
      {err && <span className="muted small">{err}</span>}
    </span>
  );
}

/**
 * Les éléments qui viennent d'arriver dans une conversation déjà affichée (au plus trois d'un coup) : eux
 * seuls entrent en mouvement. Un historique qui se charge d'un bloc, lui, apparaît sans animation.
 */
function useFreshIds(ids: number[]): Set<number> {
  const seen = useRef<Set<number> | null>(null);
  const fresh = useRef<Set<number>>(new Set());
  const known = seen.current;
  const added = known ? ids.filter((i) => !known.has(i)) : [];
  if (known && known.size > 0 && added.length > 0 && added.length <= 3) added.forEach((i) => fresh.current.add(i));
  seen.current = new Set(ids);
  return fresh.current;
}

/** « Réflexion… 12 s » : le temps depuis que le modèle s'est remis à réfléchir. */
function Thinking() {
  const [secs, setSecs] = useState(0);
  useEffect(() => {
    const from = Date.now();
    const t = setInterval(() => setSecs(Math.round((Date.now() - from) / 1000)), 1000);
    return () => clearInterval(t);
  }, []);
  return (
    <>
      {tr("Réflexion…")}
      {secs > 1 && <span aria-hidden="true"> {fmtDuration(secs)}</span>}
    </>
  );
}

/**
 * Le raisonnement du modèle, rendu en Markdown : avec `live`, ouvert pendant qu'il réfléchit et replié dès que la
 * réponse commence (« Raisonnement · 12 s ») ; sinon replié d'emblée. La personne garde la main : un clic sur le
 * titre l'ouvre ou le ferme, et ce choix prime.
 */
function ReasoningBlock({ text, streaming, answering, live }: { text: string; streaming: boolean; answering: boolean; live: boolean }) {
  const thinking = streaming && !answering;
  const start = useRef(Date.now());
  const end = useRef<number | null>(null);
  const [, tick] = useState(0);
  const [pick, setPick] = useState<boolean | null>(null);
  if (!thinking && end.current === null) end.current = Date.now();
  useEffect(() => {
    if (!thinking) return;
    const t = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, [thinking]);
  const secs = Math.max(0, Math.round(((end.current ?? Date.now()) - start.current) / 1000));
  const open = pick ?? (live && thinking);
  return (
    <details
      className={`reasoning${thinking ? " thinking" : ""}`}
      open={open}
      onToggle={(e) => {
        const o = (e.currentTarget as HTMLDetailsElement).open;
        if (o !== open) setPick(o);
      }}
    >
      <summary>
        {thinking ? <span className="spinner" aria-hidden="true" /> : <Icon name="brain" size={14} />}
        {tr("Raisonnement")}
        {secs >= 2 ? ` · ${fmtDuration(secs)}` : ""}
      </summary>
      <div className="reasoning-body">
        <Markdown text={text} />
      </div>
    </details>
  );
}

/** Ce que la personne a écrit dans cette conversation (sans pièces jointes ni rapports de tâches), du plus ancien au plus récent. */
const sentMessages = (items: Item[]): string[] => items.flatMap((i) => (i.kind === "user" && !isCronReport(i.text) && !codeNotice(i.text) && !interviewAnswers(i.text) ? [splitAttachments(i.text).body] : [])).filter((t) => t.trim() !== "");

const toolFailedRaw = (r: unknown): boolean => !!r && typeof (r as { error?: unknown }).error === "string" && (r as { error: string }).error !== "";

/** Le bloc qui suit un texte est du travail (outil, ou nouveau texte de l'agent) : ce texte n'est qu'une étape. */
const isStep = (next: ReturnType<typeof groupItems>[number] | undefined): boolean => !!next && (next.kind === "tools" || next.item.kind === "tool" || next.item.kind === "assistant");

/** Actions d'une réponse, visibles au survol ou au clavier : copier le texte, lire à voix haute, reprendre d'ici. */
function AnswerActions({ text, step, onBranch, pinned, onPin, onRegenerate, rate }: { rate?: React.ReactNode; text: string; /** Texte d'une étape, suivi d'outils : les actions ne prennent pas de place. */ step?: boolean; onBranch?: () => void; pinned?: boolean; onPin?: () => void; onRegenerate?: () => void }) {
  const [copied, setCopied] = useState(false);
  return (
    <div className={`msg-actions${step ? " step" : ""}`}>
      <button
        type="button"
        className="msg-act"
        onClick={() => {
          void copyText(text).then((ok) => {
            if (!ok) return;
            setCopied(true);
            setTimeout(() => setCopied(false), 1500);
          });
        }}
      >
        <Icon name={copied ? "check" : "copy"} size={14} />
        <span className="act-txt">{copied ? tr("Copié") : tr("Copier")}</span>
      </button>
      {rate}
      <SpeakButton text={text} />
      {onRegenerate && (
        <button type="button" className="msg-act" title={tr("Refaire la réponse : l'échange est retiré puis votre message est renvoyé")} onClick={onRegenerate}>
          <Icon name="refresh" size={14} />
          <span className="act-txt">{tr("Régénérer")}</span>
        </button>
      )}
      {onPin && (
        <button type="button" className={`msg-act${pinned ? " on" : ""}`} aria-pressed={pinned} onClick={onPin} title={tr("Garder ce message sous la main")}>
          <Icon name="pin" size={14} />
          <span className="act-txt">{pinned ? tr("Épinglé") : tr("Épingler")}</span>
        </button>
      )}
      {onBranch && (
        <button type="button" className="msg-act" title={tr("Nouvelle conversation qui garde l'échange jusqu'à cette réponse")} onClick={onBranch}>
          <Icon name="git" size={14} />
          <span className="act-txt">{tr("Reprendre d'ici")}</span>
        </button>
      )}
    </div>
  );
}

const ROUTE_TIERS: Record<string, string> = { simple: "Simple", intermediate: "Intermédiaire", complex: "Complexe" };
const ROUTE_EFFORTS: Record<string, string> = { none: "aucun", minimal: "minimal", low: "faible", medium: "moyen", high: "élevé", xhigh: "très élevé", max: "maximal" };

/** « Complexe · effort élevé » : palier évalué par le routeur `auto` et effort associé. */
function routeLabel(r: { tier: string; effort?: string; fallback?: boolean }): string {
  const name = tr(ROUTE_TIERS[r.tier] ?? r.tier);
  // Le routeur n'a pas pu trancher (erreur, délai, doute) : le palier de repli a servi.
  const tier = r.fallback ? tr("{0} (repli : le routeur n'a pas tranché)", name) : name;
  return r.effort ? tr("{0} · effort {1}", tier, tr(ROUTE_EFFORTS[r.effort] ?? r.effort)) : tier;
}

function ItemView({ rate, item, reasoning, fresh, step, session, onBranch, pinned, onPin, onEdit, onRegenerate, plan }: { rate?: React.ReactNode; session?: string; item: Item; reasoning: Reasoning; fresh?: boolean; step?: boolean; onBranch?: () => void; pinned?: boolean; onPin?: () => void; onEdit?: () => void; onRegenerate?: () => void; plan?: { steps: Step[]; latest: boolean } }) {
  const enter = fresh ? " enter" : "";
  const notice = item.kind === "user" ? codeNotice(item.text) : null;
  const answers = item.kind === "user" ? interviewAnswers(item.text) : null;
  switch (item.kind) {
    case "user":
      // Le rapport d'une tâche planifiée (livraison `new` / `origin`) est stocké comme un message `user`,
      // mais c'est du Markdown produit par le job : on le rend comme une réponse, pas comme une bulle de texte brut.
      if (isCronReport(item.text)) {
        return (
          <div className={`msg assistant${enter}`} data-item={item.id}>
            <Markdown text={item.text} />
            <AnswerActions text={item.text} onBranch={onBranch} pinned={pinned} onPin={onPin} />
          </div>
        );
      }
      // Un tour lancé par le suivi d'une PR ou par une issue : personne n'a écrit cette consigne.
      if (notice) {
        return (
          <details className={`pr-notice${enter}`} data-item={item.id}>
            <summary><Icon name="branch" size={13} /> {notice}</summary>
            <p>{item.text}</p>
          </details>
        );
      }
      // Les réponses d'une interview, posées par le serveur.
      if (answers) {
        return (
          <details className={`pr-notice${enter}`} data-item={item.id} open>
            <summary><Icon name="check" size={13} /> {answers.label}</summary>
            <Markdown text={answers.body} />
          </details>
        );
      }
      return (
        <div className={`msg user${enter}`} data-turn={item.id} data-item={item.id}>
          {onPin && (
            <button type="button" className={`user-pin${pinned ? " on" : ""}`} aria-pressed={pinned} aria-label={pinned ? tr("Retirer l'épingle") : tr("Épingler ce message")} title={pinned ? tr("Retirer l'épingle") : tr("Épingler")} onClick={onPin}>
              <Icon name="pin" size={14} />
            </button>
          )}
          {onEdit && (
            <button type="button" className="user-pin" aria-label={tr("Modifier ce message")} title={tr("Modifier ce message : l'échange est retiré, le texte revient dans la zone de saisie")} onClick={onEdit}>
              <Icon name="pencil" size={14} />
            </button>
          )}
          <UserBubble text={item.text} />
        </div>
      );
    case "assistant":
      return (
        <div className={`msg assistant${enter}`} data-item={item.id}>
          {item.reasoning && <ReasoningBlock text={item.reasoning} streaming={item.streaming} answering={item.text !== ""} live={reasoning === "shown"} />}
          {item.text && <Markdown text={item.text} />}
          {item.streaming && <span className="caret" aria-hidden />}
          {item.route && <div className="msg-route">{routeLabel(item.route)}</div>}
          {item.text && !item.streaming && <AnswerActions rate={step ? undefined : rate} text={item.text} step={step} onBranch={onBranch} pinned={pinned} onPin={onPin} onRegenerate={onRegenerate} />}
          {item.interrupted && <div className="muted small">{tr("— interrompu")}</div>}
          {item.cut && <div className="muted small">{tr("— réponse incomplète : le modèle a atteint sa limite de sortie. Demandez-lui de continuer.")}</div>}
        </div>
      );
    case "tool":
      // Un appel qui a échoué reste une ligne d'outil en erreur : il n'a rien changé au plan.
      if (item.name === TODO_TOOL && plan && !toolFailedRaw(item.result)) return <PlanCard steps={plan.steps} latest={plan.latest} />;
      // `artifact`, ou une génération de vidéo / d'image qui a publié son fichier ; un refus ou un échec reste une ligne d'outil.
      if (item.name === ARTIFACT_TOOL || (ARTIFACT_TOOLS.includes(item.name) && parseToolResult(item.result))) {
        const card = <ArtifactCard args={item.args} result={item.result} running={item.status === "running"} />;
        return fresh ? <div className="enter">{card}</div> : card;
      }
      if (isInterviewCall(item.name) && session) {
        const made = interviewResult(item.result);
        if (made) return <InterviewCard session={session} {...made} />;
      }
      return fresh ? <div className="enter"><ToolView tool={item} /></div> : <ToolView tool={item} />;
    case "note":
      return <div className={`note ${item.level}${enter}`}>{item.text}</div>;
  }
}

/** La mascotte de l'écran vide : un clic la fait réagir (content, au travail, songeuse), puis elle se rendort. */
function PokeMascot({ base }: { base: "idle" | "error" }) {
  const [poked, setPoked] = useState<"success" | "working" | "thinking" | null>(null);
  const n = useRef(0);
  useEffect(() => {
    if (!poked) return;
    const t = setTimeout(() => setPoked(null), 2200);
    return () => clearTimeout(t);
  }, [poked]);
  if (base === "error") return <Mascot state="error" width={176} />;
  return (
    <button
      type="button"
      className={`mascot-btn${poked ? " poked" : ""}`}
      aria-label={tr("Saluer la mascotte")}
      title={tr("Dites bonjour")}
      onClick={() => {
        n.current += 1;
        setPoked((["success", "working", "thinking"] as const)[n.current % 3] ?? "success");
      }}
    >
      {["success", "working", "thinking"].map((s) => (
        <link key={s} rel="preload" as="image" href={`/mascot/${s}.svg`} />
      ))}
      <Mascot state={poked ?? "idle"} width={176} />
    </button>
  );
}

/** Les messages en attente de chaque conversation, gardés quand on quitte le chat pour une autre page. */
let waitingKept: Record<string, Waiting> = {};
let waitingId = 1;

/** La conversation ouverte. `surface` : le chat, ou le mode Code (une session liée à un dépôt GitHub). */
export function Chat({ surface = "chat" }: { surface?: Surface }) {
  const conv = useConv();
  const st = useConvState();
  useSurface(surface);
  const coding = surface === "code";
  const code = useCodeStatus(coding && st.conn === "open");
  const [draft, setDraft] = useDraft(st.storedId, !!st.fromDraft, coding ? "new-code" : undefined);
  const [menu, setMenu] = useState(false);
  const [files, setFiles] = useState(false);
  const [review, setReview] = useState(false);
  const [screen, setScreen] = useState(false);
  // Le volet des sous-agents : fermé (`undefined`), leur liste (`null`), ou celui que l'on suit.
  const [follow, setFollow] = useState<string | null | undefined>(undefined);
  // Les programmes du bureau isolé (aucun : il est éteint), et l'envie d'y montrer une tâche.
  const [apps, setApps] = useState<ScreenApp[]>([]);
  const [showTask, setShowTask] = useState(false);
  useEffect(() => {
    if (st.conn !== "open") return;
    let stop = false;
    rpc<{ apps: ScreenApp[] }>("computer.apps", {}).then((r) => !stop && setApps(r.apps ?? []), () => undefined);
    return () => {
      stop = true;
    };
  }, [st.conn]);
  // Une conversation neuve naît quand on y montre une tâche : le volet, demandé avant, reste ouvert.
  const showBorn = useRef(false);
  // L'artefact ouvert à droite, et un compteur qui relance sa lecture quand l'agent en écrit une version.
  const [artifact, setArtifact] = useState<string | null>(null);
  const [artifactRev, setArtifactRev] = useState(0);
  // `q` : un mot trouvé par la recherche de la liste ; `n` remonte la barre à chaque recherche.
  const [finding, setFinding] = useState<{ q: string; n: number } | null>(null);
  const findingFor = useRef(st.storedId);
  const [reading, setReading] = useState(false);
  useEffect(() => {
    setReading(currentReading());
    const sync = () => setReading(currentReading());
    const onKey = (e: KeyboardEvent) => {
      if (e.altKey && e.code === "KeyL" && !e.ctrlKey && !e.metaKey) {
        e.preventDefault();
        applyReading(!currentReading());
      }
    };
    window.addEventListener(LAYOUT_EVENT, sync);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener(LAYOUT_EVENT, sync);
      window.removeEventListener("keydown", onKey);
    };
  }, []);
  // Ctrl/⌘ F ouvre la recherche de la conversation tant que le focus est dans le chat ; une seconde frappe rend la main
  // à la recherche du navigateur.
  useEffect(() => {
    const show = (q: string) => {
      findingFor.current = conv.getState().storedId;
      setFinding((f) => ({ q, n: (f?.n ?? 0) + 1 }));
    };
    const open = (e: Event) => show(typeof (e as CustomEvent).detail === "string" ? (e as CustomEvent<string>).detail : "");
    const onKey = (e: KeyboardEvent) => {
      if (!(e.ctrlKey || e.metaKey) || e.key.toLowerCase() !== "f" || e.shiftKey || e.altKey) return;
      const t = e.target as HTMLElement | null;
      if (t?.closest?.(".findbar")) return; // déjà ouverte : le navigateur reprend la main
      if (t && t !== document.body && !t.closest?.(".chat")) return;
      e.preventDefault();
      show("");
    };
    window.addEventListener(FIND_EVENT, open);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener(FIND_EVENT, open);
      window.removeEventListener("keydown", onKey);
    };
  }, []);
  // Une recherche vaut pour sa conversation : en changer la ferme.
  useEffect(() => {
    if (findingFor.current !== st.storedId) setFinding(null);
  }, [st.storedId]);
  useEffect(() => {
    const open = () => setFiles(true);
    window.addEventListener(FILES_EVENT, open);
    return () => window.removeEventListener(FILES_EVENT, open);
  }, []);
  // Un artefact s'ouvre à droite (une carte du fil, ou la palette) ; les autres volets se ferment.
  useEffect(() => {
    const open = (e: Event) => {
      const id = (e as CustomEvent<string>).detail;
      if (typeof id !== "string") return;
      void leaveArtifact(() => {
        setFiles(false);
        setReview(false);
        setScreen(false);
        setArtifact(id);
        setArtifactRev((r) => r + 1);
      });
    };
    window.addEventListener(OPEN_ARTIFACT_EVENT, open);
    return () => window.removeEventListener(OPEN_ARTIFACT_EVENT, open);
  }, []);
  // Pendant un tour, l'artefact que l'agent vient d'écrire s'ouvre de lui-même (et se recharge à chaque version).
  // Un historique chargé n'ouvre rien ; changer de conversation ferme le volet.
  const lastArtifact = useMemo(() => {
    for (let i = st.items.length - 1; i >= 0; i--) {
      const it = st.items[i]!;
      if (it.kind !== "tool" || !ARTIFACT_TOOLS.includes(it.name)) continue;
      const r = parseToolResult(it.result);
      if (r && r.action !== "read" && r.action !== "list") return `${r.artifact.id}:${r.artifact.version}`;
    }
    return "";
  }, [st.items]);
  const seenArtifact = useRef<string | null>(null);
  useEffect(() => {
    const before = seenArtifact.current;
    seenArtifact.current = lastArtifact;
    if (before === null || !lastArtifact || lastArtifact === before || !st.running) return;
    // Une modification en cours dans le volet n'est jamais fermée d'office : la carte du fil permet d'ouvrir le nouveau.
    if (hasUnsaved()) return;
    setFiles(false);
    setReview(false);
    setArtifact(lastArtifact.split(":")[0]!);
    setArtifactRev((r) => r + 1);
  }, [lastArtifact, st.running]);
  // Un autre volet de droite demandé ensuite prend la place de celui des sous-agents ; changer de conversation le ferme.
  const followed = files || review ? undefined : follow;
  const openFollow = (id: string | null) => {
    setFiles(false);
    setReview(false);
    setFollow(id);
  };
  useEffect(() => {
    if (files || review) setFollow(undefined);
  }, [files, review]);
  useEffect(() => setFollow(undefined), [artifact, artifactRev, screen, st.storedId]);
  // L'agent se sert d'un écran : le volet s'ouvre de lui-même, une fois par conversation, là où il ne cache pas le fil
  // (ses cartes d'accord sont dedans).
  const usesScreen = useMemo(() => st.items.some((it) => it.kind === "tool" && it.name === "computer" && !onTheirComputer(it.args)), [st.items]);
  const knewScreen = useRef<string | null>(null);
  useEffect(() => {
    if (!usesScreen || !st.storedId || knewScreen.current === st.storedId) return;
    knewScreen.current = st.storedId;
    if (!st.running || hasUnsaved() || !window.matchMedia("(min-width: 901px)").matches) return;
    setFiles(false);
    setReview(false);
    setScreen(true);
  }, [usesScreen, st.running, st.storedId]);
  useEffect(() => {
    setArtifact(null);
    if (!showBorn.current) setScreen(false);
    showBorn.current = false;
    seenArtifact.current = null;
  }, [st.storedId]);
  const endRef = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  // Loin du bas : un bouton y ramène (et dit s'il s'est passé quelque chose entre-temps).
  const [away, setAway] = useState(false);
  const scroller = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLTextAreaElement>(null);
  // Mentions @ : position du curseur, ligne choisie, conversations récentes (lues au premier @).
  const [caret, setCaret] = useState(0);
  const [mIdx, setMIdx] = useState(0);
  const [mSessions, setMSessions] = useState<Mention[] | null>(null);
  // Commandes « / » : les skills du profil (lus à la première frappe de « / »).
  const [skills, setSkills] = useState<SlashCommand[] | null>(null);
  // Fin de tour : « fini » (ou « erreur » si le tour s'est terminé sur une erreur) quelques secondes, sauf si interrompu.
  const [outcome, setOutcome] = useState<"success" | "error" | "tired" | null>(null);
  const [took, setTook] = useState(0);
  const wasRunning = useRef(false);
  const startedAt = useRef(0);
  const outcomeOf = useRef(st.storedId);
  useEffect(() => {
    if (outcomeOf.current !== st.storedId) {
      // Une autre conversation : quitter un tour en cours n'est pas l'avoir fini.
      outcomeOf.current = st.storedId;
      startedAt.current = Date.now();
      setOutcome(null);
    } else if (st.running) {
      if (!wasRunning.current) startedAt.current = Date.now();
      setOutcome(null);
    } else if (wasRunning.current) {
      const last = st.items[st.items.length - 1];
      const failed = last?.kind === "note" && last.level === "error";
      const interrupted = last?.kind === "assistant" && !!last.interrupted;
      setTook((Date.now() - startedAt.current) / 1000);
      // Contexte presque plein : la mascotte est fatiguée et le dit.
      if (!interrupted) setOutcome(failed ? "error" : (st.usage.contextPercent ?? 0) >= 85 ? "tired" : "success");
    }
    wasRunning.current = st.running;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [st.running, st.items, st.storedId]);
  useEffect(() => {
    // Une erreur reste affichée, avec son bouton « Réessayer », jusqu'au prochain tour.
    if (!outcome || outcome === "error") return;
    const t = setTimeout(() => setOutcome(null), outcome === "tired" ? 7000 : 3500);
    return () => clearTimeout(t);
  }, [outcome]);
  const recalled = useRef(-1);
  const lastUser = [...st.items].reverse().find((it) => it.kind === "user");
  const lastUserText = lastUser?.text ?? "";
  const lastAssistantId = [...st.items].reverse().find((it) => it.kind === "assistant")?.id;
  // Un message resté sans réponse (erreur, arrêt du serveur…), y compris en rouvrant la conversation plus tard.
  const unanswered = !st.running && !!st.liveId && st.cards.length === 0 && !!lastUserText && !isCronReport(lastUserText) && st.items.slice(st.items.lastIndexOf(lastUser!) + 1).every((it) => it.kind === "note");
  const { ask, confirm, dialogs } = useDialogs();
  /** From a bad answer: what was expected, then the `neo eval` file, to read and keep (#160). */
  const testCase = async (answer: number) => {
    const expected = await ask({ title: tr("Préparer un cas de test"), help: tr("Le fichier reprend vos messages tels quels : relisez-le avant de le partager."), label: tr("La bonne réponse doit contenir"), ok: tr("Télécharger le fichier") });
    if (!expected) return;
    const messages = st.items.flatMap((i) => (i.kind === "user" && i.id < answer ? [i.text] : []));
    const url = URL.createObjectURL(new Blob([evalCase({ agent: barProfile, model: barModel, messages, expected })], { type: "application/yaml" }));
    const link = Object.assign(document.createElement("a"), { href: url, download: "cas-de-test.yaml" });
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  };
  const [sharing, setSharing] = useState(false);
  // Conversation vocale : proposée à la place d'« Envoyer » tant que rien n'est écrit.
  const [talkable, setTalkable] = useState(false);
  const [talk, setTalk] = useState(false);
  const connected = st.conn === "open";
  useEffect(() => {
    if (connected) voiceConfig().then((c) => setTalkable(canTalk(c)), () => undefined);
  }, [connected]);
  const runningTool = st.items.find((it) => it.kind === "tool" && it.status === "running");
  const tail = st.items[st.items.length - 1];
  const answering = tail?.kind === "assistant" && tail.streaming && tail.text !== "";

  // Suit le flux, sauf si la personne a remonté dans l'historique. Le défilement est INSTANTANÉ : animé, il
  // laissait des positions intermédiaires que `onScroll` prenait pour un retour en arrière (le flux grandit
  // plus vite que l'animation), et le suivi s'arrêtait en plein milieu d'une réponse.
  // Un écran d'accueil (rien n'est dit encore) se lit depuis le haut.
  const started = useRef(false);
  started.current = st.items.length > 0;
  const toEnd = useCallback(() => {
    const el = scroller.current;
    if (el && stick.current && started.current) el.scrollTo({ top: el.scrollHeight, behavior: "instant" });
  }, []);
  useEffect(toEnd, [toEnd, st.items, st.cards, st.status, outcome]);
  // Ce qui change la hauteur sans changer les éléments : coloration du code, images, clavier virtuel,
  // champ de saisie qui grandit, barre d'adresse du navigateur mobile.
  useEffect(() => {
    const el = scroller.current;
    if (!el) return;
    const ro = new ResizeObserver(toEnd);
    ro.observe(el);
    for (const child of Array.from(el.children)) ro.observe(child);
    const mo = new MutationObserver((muts) => {
      for (const m of muts) m.addedNodes.forEach((n) => n instanceof Element && ro.observe(n));
      toEnd();
    });
    mo.observe(el, { childList: true });
    window.visualViewport?.addEventListener("resize", toEnd);
    return () => {
      ro.disconnect();
      mo.disconnect();
      window.visualViewport?.removeEventListener("resize", toEnd);
    };
  }, [toEnd]);

  // Le champ grandit avec le texte (jusqu'à 40 % de la hauteur), puis défile.
  useEffect(() => {
    const el = field.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, window.innerHeight * 0.4)}px`;
  }, [draft]);

  // File d'attente : ce qu'on écrit pendant un tour part à la fin du tour, un message à la fois.
  // Chaque conversation a la sienne : elle attend son retour, et ne part jamais dans une autre.
  const [waiting, setWaiting] = useState(waitingKept);
  const queueKey = draftKey(st.storedId);
  const { items: queue, paused } = waiting[queueKey] ?? NOTHING;
  const patchQueue = (f: (w: Waiting) => Waiting) => {
    waitingKept = patchWaiting(waitingKept, queueKey, f);
    setWaiting(waitingKept);
  };
  const setQueue = (f: (q: Queued[]) => Queued[]) => patchQueue((w) => ({ ...w, items: f(w.items) }));
  const setPaused = (on: boolean) => patchQueue((w) => ({ ...w, paused: on }));
  const draining = useRef("");
  useEffect(() => {
    if (st.running) draining.current = "";
    if (st.opening || draining.current === queueKey) return;
    const d = drain(queue, { running: st.running, open: st.conn === "open", cards: st.cards.length, paused });
    if (!d) return;
    draining.current = queueKey;
    setTimeout(() => (draining.current = ""), 5000);
    setQueue(() => d.rest);
    stick.current = true;
    void conv.send(d.send.text);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [queue, queueKey, st.running, st.conn, st.cards.length, st.opening, paused]);
  const stop = () => {
    // Arrêter, c'est tout arrêter : la file attend que la personne la reprenne.
    if (queue.length > 0) setPaused(true);
    void conv.interrupt();
  };

  // Comparer : les modèles choisis dans la barre (`null` : elle est fermée). Le prochain message leur est posé à tous.
  const [picks, setPicks] = useState<string[] | null>(null);
  const compare = st.compare ?? null;
  const closeCompare = async () => {
    const lost = compare?.answers.some((a) => a.status === "done");
    const ok = !lost || (await confirm({ title: tr("Fermer la comparaison ?"), help: tr("Aucune réponse n'est gardée."), ok: tr("Fermer") }));
    if (ok) await conv.closeCompare().catch(fail);
  };

  const submit = () => {
    if ((!draft.trim() && attach.ready.length === 0) || attach.busy || st.conn !== "open" || st.opening) return;
    if ((st.running || queue.length > 0) && queue.length >= QUEUE_MAX) return conv.note(tr("{0} messages attendent déjà : laissez-en partir un, ou retirez-en.", QUEUE_MAX));
    // Une commande de l'interface (« /compact »…) s'exécute ; elle ne part jamais au modèle. Un « /mot » inconnu, ni commande
    // ni skill du catalogue, n'est pas envoyé non plus (une faute de frappe ne doit pas lancer un tour).
    const cmd = attach.ready.length === 0 ? parseSlash(draft) : null;
    if (cmd) {
      const known = runNative(cmd.name, cmd.arg);
      const isSkill = !!skills?.some((c) => c.name === cmd.name);
      if (known || (skills && !isSkill && draft.trim() === `/${cmd.name}`)) {
        setDraft("");
        setCaret(-1);
        if (!known) conv.note(tr("Commande inconnue : /{0}. Tapez /help pour la liste.", cmd.name));
        return;
      }
    }
    if (coding && !live && !draftReady(pre.code)) return;
    if (compare) return; // Le composeur dit déjà ce qu'il attend.
    if (picks) {
      if (attach.ready.length > 0) return conv.note(tr("Une comparaison ne prend pas de pièce jointe : retirez-la d'abord."));
      const asked = draft;
      rememberPicks(localStorage, picks);
      setDraft("");
      stick.current = false;
      conv.compareModels(asked.trim(), picks).then(
        () => setPicks(null),
        (e: unknown) => {
          conv.note(errorText(e), "error");
          setDraft(asked);
        },
      );
      return;
    }
    const text = composeMessage(draft, attach.ready);
    const typed = draft;
    setDraft("");
    attach.clear();
    stick.current = true;
    if (st.running || queue.length > 0) {
      setQueue((q) => enqueue(q, text, waitingId++));
      return;
    }
    // La session n'a pas pu s'ouvrir : ce qui était tapé revient, avec la raison.
    conv.send(text).catch((e: unknown) => {
      conv.note(codeText(errorText(e)), "error");
      setDraft(typed);
    });
  };

  const profileList = useProfiles(st.conn === "open");
  // Avant le premier message il n'y a pas de session : la barre montre (et règle) le brouillon `st.draft`,
  // appliqué à l'ouverture de la session ; ensuite elle montre la session elle-même.
  const live = !!st.liveId;
  const pre = st.draft;
  const barProfile = live ? st.profile : (pre.profile ?? profileList.find((p) => p.preferred)?.name ?? profileList.find((p) => p.is_default)?.name ?? profileList[0]?.name);
  useEffect(() => setVoiceAgent(barProfile), [barProfile]);
  const barModel = live ? st.model : (pre.model ?? profileList.find((p) => p.name === barProfile)?.model ?? "");
  const barEffort = (live ? st.reasoningEffort : pre.effort) || "";
  const barApproval = (live ? st.approvalMode : pre.approval) || "manual";
  const barFast = live ? !!st.fast : !!pre.fast;
  const barPlanReview = live ? !!st.planReview : !!pre.planReview;
  const barPlanMode = live ? !!st.planMode : !!pre.planMode;
  const barFan = live ? !!st.fanOut : !!pre.fanOut;
  const fanLimits = useFanLimits(st.conn === "open");
  // Le mode vaut aussi pour un seul message, quand on l'y écrit.
  const fanNow = !!fanLimits && (barFan || mentionsFan(draft));
  const modelDetail = useModelDetail(barModel, barProfile);
  // La pastille dit le niveau réellement appliqué : un niveau que ce modèle n'a pas y devient le plus proche.
  const effortApplied = barEffort && nearestEffort(barEffort, effortSteps(modelDetail?.effort_levels));
  const effortPill = effortApplied ? effortLabel(effortApplied) : undefined;
  const [providersRev, setProvidersRev] = useState(0);
  const providers = useProviders(barProfile, providersRev);
  const compareModels = useMemo(() => comparable(providers), [providers]);
  const locked = st.conn === "open" && st.items.length === 0 && !st.opening ? lockedProvider(barModel, providers) : null;
  const refused = isRefused(st);
  // Projets du profil choisi (avec dossier, ou gérés : un espace partagé sans dossier d'hôte), proposés tant que la conversation n'est pas ouverte.
  const [projectChoices, setProjectChoices] = useState<Project[]>([]);
  useEffect(() => {
    if (live || st.conn !== "open") return;
    let on = true;
    projectTree(barProfile)
      .then((l) => on && setProjectChoices(l.filter((p) => !p.isNoProject && (projectCwd(p) || (isManaged(p) && !p.shared)))))
      .catch(() => on && setProjectChoices([]));
    return () => {
      on = false;
    };
  }, [live, st.conn, barProfile]);
  const fresh = useFreshIds(st.items.map((it) => it.id));
  const reasoning = useReasoning().mode;
  const blocks = useMemo(() => groupItems(reasoning === "hidden" ? withoutReasoning(st.items) : st.items), [st.items, reasoning]);
  const plan = useMemo(() => {
    const p = planOf(st.items);
    const ids = [...p.at.keys()];
    return { ...p, lastId: ids[ids.length - 1] ?? -1 };
  }, [st.items]);
  const attach = useAttachments(conv);
  // Une pièce jointe est rangée dans sa conversation : elle ne suit pas dans une autre.
  const attachFor = useRef(st.storedId);
  useEffect(() => {
    if (attachFor.current === st.storedId) return;
    attachFor.current = st.storedId;
    if (!st.fromDraft) attach.clear();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [st.storedId]);
  const picker = useRef<HTMLInputElement>(null);
  const imagePicker = useRef<HTMLInputElement>(null);
  const cameraPicker = useRef<HTMLInputElement>(null);
  const touch = useTouch();
  const [dragging, setDragging] = useState(false);
  // Messages épinglés de la conversation (gardés dans le navigateur).
  const [pins, setPins] = useState<Pin[]>([]);
  const pinsFor = useRef<string | null>(null);
  useEffect(() => {
    pinsFor.current = st.storedId;
    try {
      setPins(st.storedId ? loadPins(localStorage, st.storedId) : []);
    } catch {
      setPins([]);
    }
  }, [st.storedId]);
  const updatePins = (f: (p: Pin[]) => Pin[]) =>
    setPins((p) => {
      const next = f(p);
      if (pinsFor.current) {
        try {
          savePins(localStorage, pinsFor.current, next);
        } catch {
          /* sans stockage, les repères ne survivent pas à la page */
        }
      }
      return next;
    });
  const jumpTo = (id: number) => scroller.current?.querySelector(`[data-item="${id}"]`)?.scrollIntoView({ block: "center", behavior: "smooth" });
  const turnChanges = useTurnChanges(st);
  const [ratings, rate] = useRatings(st.storedId, st.conn === "open");
  const suggestions = useSuggestions(st.items.length === 0, st.conn === "open", st.storedId, profileList.find((p) => p.name === barProfile)?.examples);
  // Rang de chaque réponse non vide de l'assistant : sert à retrouver le message côté serveur.
  const answerRank = useMemo(() => {
    const m = new Map<number, number>();
    for (const it of st.items) if (it.kind === "assistant" && it.text.trim() !== "") m.set(it.id, m.size);
    return m;
  }, [st.items]);
  const usagePct = st.usage.contextPercent;
  const fail = (e: unknown) => conv.note(errorText(e), "error");

  // Une source citée dans une réponse (`docs/bail.pdf#page=12`) : le PDF s'ouvre à sa page, le reste se télécharge.
  const linkFail = useRef(fail);
  linkFail.current = fail;
  const fileLinks = useMemo(
    () => ({
      find: (href?: string) => fileOfLink(href, st.storedId ?? ""),
      open: (f: { path: string; page?: number }) =>
        void (isPdf(f.path) ? openPdf(f.path, f.page) : downloadFile(f.path, f.path.slice(f.path.lastIndexOf("/") + 1))).catch((e) => linkFail.current(e)),
    }),
    [st.storedId],
  );

  const setKey = (key: "reasoning_effort" | "approval_mode", value: string) => {
    if (!live) return conv.setDraft(key === "reasoning_effort" ? { effort: value } : { approval: value });
    void conv.call("config.set", { key, value }).catch(fail);
  };
  const setFast = (value: string) => {
    if (!live) return conv.setDraft({ fast: value === "fast" });
    void conv
      .call<{ supported?: boolean }>("config.set", { key: "fast", value })
      .then((r) => {
        if (value === "fast" && r.supported === false)
          conv.note(tr("Ce modèle n'a pas de mode rapide : déclarez `fast_tier` dans son entrée de `models` (config.yaml)."), "info");
      })
      .catch(fail);
  };
  const togglePlanMode = () => {
    if (!live) return conv.setDraft({ planMode: !barPlanMode });
    void conv
      .call("config.set", { key: "plan_mode", value: st.planMode ? "off" : "on" })
      .then(() => conv.setPlanMode(!st.planMode))
      .catch(fail);
  };
  const setFan = (on: boolean) => {
    if (!live) return conv.setDraft({ fanOut: on });
    void conv.call("config.set", { key: "fan_out", value: on ? "on" : "off" }).catch(fail);
  };
  const togglePlanReview = () => {
    if (!live) return conv.setDraft({ planReview: !barPlanReview });
    void conv.call("config.set", { key: "plan_review", value: st.planReview ? "0" : "1" }).catch(fail);
  };

  const handleModelChange = (model: string) => {
    if (!model || model === barModel) return;
    if (!live) return conv.setDraft({ model });
    void conv.setModel(model).catch(fail);
  };

  const wsLabel = st.workspaceName || tr("Espace partagé");
  const mention = caret >= 0 ? mentionAt(draft, caret) : null;
  const mAgents: Mention[] = profileList.map((p) => ({ kind: "agent", id: p.name, label: agentName(p.name, p.display_name) }));
  const mList = mention ? candidates(mention.query, mAgents, mSessions ?? []) : [];
  useEffect(() => {
    if (!mention || mSessions) return;
    listSessions({ limit: 30 }).then(
      (rows) => setMSessions(rows.map((r) => ({ kind: "session" as const, id: r.id, label: sessionLabel(r) }))),
      () => setMSessions([]),
    );
  }, [!!mention, mSessions]);
  const pickMention = (m: Mention) => {
    if (!mention) return;
    const r = applyMention(draft, mention.start, caret, m);
    setDraft(r.text);
    setCaret(-1);
    requestAnimationFrame(() => {
      field.current?.focus();
      field.current?.setSelectionRange(r.caret, r.caret);
    });
  };
  /** Refait la dernière réponse : retire le dernier échange (message et réponse), puis renvoie le message. */
  const regenerate = () => {
    if (!lastUserText || st.running || !live) return;
    stick.current = true;
    setOutcome(null);
    void conv.redo(lastUserText).catch(fail);
  };
  /** Modifie le dernier message : l'échange est retiré (après confirmation) et le texte revient dans la zone de saisie. */
  const editLast = async () => {
    if (!lastUserText || st.running || !live) return;
    const ok = await confirm({
      title: tr("Modifier votre dernier message ?"),
      help: tr("Le message et sa réponse sont retirés ; le texte revient dans la zone de saisie."),
      ok: tr("Modifier"),
    });
    if (!ok) return;
    try {
      if (!(await conv.undo())) return;
      const { body, items } = splitAttachments(lastUserText);
      setDraft(body);
      attach.restore(items);
      requestAnimationFrame(() => field.current?.focus());
    } catch (e) {
      fail(e);
    }
  };
  const slash = caret >= 0 && !mention ? slashAt(draft, caret) : null;
  const sAll = useMemo(() => [...nativeCommands(), ...(skills ?? [])], [skills]);
  const sList = slash ? slashCandidates(slash.query, sAll) : [];
  useEffect(() => {
    if (!slash || skills || st.conn !== "open") return;
    conv.call<CommandCatalog>("commands.catalog").then(
      (r) => setSkills(catalogCommands(r)),
      () => setSkills([]),
    );
  }, [!!slash, skills, st.conn]);
  const pickSlash = (c: SlashCommand) => {
    const text = `/${c.name} `;
    setDraft(text);
    setCaret(-1);
    requestAnimationFrame(() => {
      field.current?.focus();
      field.current?.setSelectionRange(text.length, text.length);
    });
  };
  /** Exécute une commande de l'interface ; `false` si `name` n'en est pas une. */
  const runNative = (name: string, arg: string): boolean => {
    const sw = parseSwitch(arg);
    switch (name) {
      case "compact":
        if (!live) conv.note(tr("Aucune conversation à compresser."));
        else if (st.running) conv.note(tr("Le tour est en cours : compressez une fois qu'il est terminé."));
        else
          void conv
            .compress()
            .then((m) => conv.note(tr("compression : {0}", m)))
            .catch(fail);
        return true;
      case "new":
        conv.startDraft();
        return true;
      case "title":
        if (!arg) conv.note(tr("Usage : /title <titre>"));
        else if (!live) conv.note(tr("Le titre se change une fois la conversation ouverte."));
        else void conv.rename(arg).catch(fail);
        return true;
      case "model":
        if (!arg) conv.note(tr("Modèle : {0}", barModel || "—"));
        else if (!live) conv.setDraft({ model: arg });
        else void conv.setModel(arg).then((m) => conv.note(tr("Modèle : {0}", m))).catch(fail);
        return true;
      case "plan": {
        const on = sw ?? !barPlanMode;
        if (on !== barPlanMode) togglePlanMode();
        conv.note(on ? tr("Mode plan activé.") : tr("Mode plan désactivé."));
        return true;
      }
      case FAN_COMMAND: {
        if (!fanLimits) {
          conv.note(tr("Le mode {0} n'est pas proposé par ce serveur.", FAN_NAME));
          return true;
        }
        const on = sw ?? !barFan;
        if (on !== barFan) setFan(on);
        conv.note(on ? tr("Mode {0} activé : l'agent peut décomposer le travail entre plusieurs sous-agents.", FAN_NAME) : tr("Mode {0} désactivé.", FAN_NAME));
        return true;
      }
      case "yolo": {
        const on = sw ?? barApproval !== "off";
        setKey("approval_mode", on ? "off" : "manual");
        conv.note(on ? tr("Autonomie : libre (les commandes sont approuvées d'office).") : tr("Autonomie : les commandes demandent votre accord."));
        return true;
      }
      case "apprendre":
      case "skill":
        if (!live) conv.note(tr("Rien à relire : la conversation n'est pas commencée."));
        else if (st.running) conv.note(tr("Le tour est en cours : relancez une fois qu'il est terminé."));
        else {
          conv.note(tr("Relecture en cours…"));
          void conv.learn().then((m) => conv.note(m)).catch(fail);
        }
        return true;
      case "undo":
        if (!live) conv.note(tr("Aucun tour à retirer."));
        else if (st.running) conv.note(tr("Le tour est en cours : interrompez-le d'abord."));
        else void conv.undo().catch(fail);
        return true;
      case "help":
        conv.note(
          tr("Commandes"),
          "info",
          sAll.map((c): [string, string] => [`/${c.name}${c.arg ? ` ${c.arg}` : ""}`, c.desc]),
        );
        return true;
      default:
        return false;
    }
  };
  const title = (st.opening ? st.opening.title : st.title) || (st.opening ? tr("Ouverture…") : st.storedId ? (coding ? tr("Session de code") : tr("Conversation")) : coding ? tr("Code") : tr("Nouvelle conversation"));
  // L'écran d'où part une session de code : ses trois champs, et les sessions ouvertes.
  const launching = coding && !live && !st.opening;

  return (
    <FileLinks.Provider value={fileLinks}>
    <div className="chat-layout">
      {!coding && (
        <div className={`sidebar-wrap${menu ? " open" : ""}`}>
          <Sidebar onPick={() => setMenu(false)} />
        </div>
      )}
      {menu && <button type="button" className="scrim" aria-label={tr("Fermer la liste")} onClick={() => setMenu(false)} />}
      <section
        className={`chat${dragging ? " dragging" : ""}`}
        onDragEnter={(e) => {
          if (e.dataTransfer.types.includes("Files")) {
            e.preventDefault();
            setDragging(true);
          }
        }}
        onDragOver={(e) => {
          if (e.dataTransfer.types.includes("Files")) e.preventDefault();
        }}
        onDragLeave={(e) => {
          if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDragging(false);
        }}
        onDrop={(e) => {
          if (!e.dataTransfer.files.length) return;
          e.preventDefault();
          setDragging(false);
          attach.add(Array.from(e.dataTransfer.files));
        }}
      >
        {dragging && (
          <div className="drop-hint" aria-hidden="true">
            <Icon name="upload" size={22} />
            {tr("Déposez pour joindre (images, fichiers)")}
          </div>
        )}
        <header className="chat-head">
          {!coding && (
            <>
              <button type="button" className="icon-btn menu-btn" aria-label={tr("Conversations")} onClick={() => setMenu(!menu)}>
                <Icon name="menu" />
              </button>
              <button type="button" className="icon-btn new-btn" aria-label={tr("Nouvelle conversation")} title={tr("Nouvelle conversation")} onClick={() => conv.startDraft()}>
                <Icon name="plus" />
              </button>
            </>
          )}
          {coding && !launching && (
            <button type="button" className="icon-btn" aria-label={tr("Toutes les sessions de code")} title={tr("Toutes les sessions de code")} onClick={() => conv.startDraft()}>
              <Icon name="chevronRight" className="back" />
            </button>
          )}
          <div className="chat-heading">
            <h1 className="chat-title">{title}</h1>
            {(coding ? profileList.length > 1 : !live || st.project || st.workspaceName || profileList.length > 1) && (
              <div className="chat-sub">
                <ProfileSwitch
                  current={barProfile ?? "default"}
                  profiles={profileList}
                  disabled={st.running || st.conn !== "open"}
                  pending={!live}
                  onPick={(name) => (!live ? conv.setDraft({ profile: name }) : coding ? conv.startDraft({ profile: name }) : void conv.create(name).catch(fail))}
                />
                {!live && !coding && (
                  <ProjectSwitch
                    current={pre.project?.id ?? null}
                    projects={projectChoices}
                    disabled={st.conn !== "open"}
                    onPick={(p) => conv.setDraft(p ? projectDraft(p) : { project: undefined })}
                  />
                )}
                {!live && pre.workspace && (
                  <span className="pswitch" title={tr("Espace partagé de la prochaine conversation")}>
                    <Icon name="folderOpen" size={13} />
                    <span>{pre.workspace}</span>
                    <button type="button" className="icon-btn" aria-label={tr("Ne pas utiliser cet espace partagé")} title={tr("Ne pas utiliser cet espace partagé")} onClick={() => conv.setDraft({ workspace: undefined })}>
                      <Icon name="close" size={12} />
                    </button>
                  </span>
                )}
                <Link href="/aide/" className="help-chip" title={tr("Agent, projet, espace partagé : comment ça s'organise")} aria-label={tr("Aide : agent, projet, espace partagé")}>
                  <Icon name="help" size={14} />
                </Link>
                {st.project && (
                  <span>
                    <span className="pswitch-k">{tr("Projet")}</span> {st.project.name}
                  </span>
                )}
                {st.project && st.workspaceName && st.workspaceName !== st.project.name && <span className="sep">/</span>}
                {!coding && st.workspaceName && st.workspaceName !== st.project?.name && st.workspaceName !== (st.profile || "default") && st.workspaceName !== "default" && (
                  <span>
                    <span className="pswitch-k">{tr("Espace")}</span> {st.workspaceName}
                  </span>
                )}
              </div>
            )}
          </div>
          <div className="chat-meta">
            <button
              type="button"
              className={`icon-btn read-btn${reading ? " on" : ""}`}
              aria-pressed={reading}
              aria-label={reading ? tr("Quitter le mode lecture") : tr("Mode lecture")}
              title={reading ? tr("Quitter le mode lecture (Alt + L)") : tr("Mode lecture : masque le rail et la liste (Alt + L)")}
              onClick={() => applyReading(!reading)}
            >
              <Icon name={reading ? "collapse" : "expand"} size={17} />
            </button>
            <PinsMenu pins={pins} items={st.items} onJump={jumpTo} onRemove={(pin) => updatePins((p) => p.filter((x) => x !== pin))} />
            <SessionCost input={st.usage.inputTokens} cached={st.usage.cachedTokens} output={st.usage.outputTokens} calls={st.usage.calls} model={modelDetail} />
            {usagePct != null && (
              <ContextGauge
                pct={usagePct}
                used={st.usage.contextUsed}
                max={st.usage.contextMax}
                busy={st.running}
                onCompress={() =>
                  conv
                    .compress()
                    .then((m) => conv.note(tr("compression : {0}", m)))
                    .catch(fail)
                }
              />
            )}
            {st.yolo && (
              <button
                type="button"
                className="yolo on"
                title={tr("Cette conversation n'affiche plus de carte d'accord pour les commandes (le plancher de sécurité reste actif). Cliquer pour redemander.")}
                onClick={() => void conv.setYolo(false).catch(fail)}
              >
                <Icon name="shield" size={15} />
                <span className="yolo-label">{tr("Sans confirmation")}</span>
              </button>
            )}
            {!!st.subagents?.length && (
              <button
                type="button"
                className={`icon-btn${followed !== undefined ? " on" : ""}`}
                aria-label={tr("Sous-agents")}
                aria-pressed={followed !== undefined}
                title={tr("Sous-agents")}
                onClick={() => (followed !== undefined ? setFollow(undefined) : openFollow(null))}
              >
                <Icon name="layers" />
              </button>
            )}
            {usesScreen && (
              <button
                type="button"
                className={`icon-btn${screen ? " on" : ""}`}
                aria-label={tr("Écran de l'agent")}
                aria-pressed={screen}
                title={tr("Écran de l'agent")}
                disabled={!st.liveId}
                onClick={() => { setFiles(false); setReview(false); setShowTask(false); setScreen(!screen); }}
              >
                <Icon name="screen" />
              </button>
            )}
            <button
              type="button"
              className={`icon-btn${files ? " on" : ""}`}
              aria-label={tr("Fichiers de l'espace de travail")}
              aria-pressed={files}
              title={tr("Fichiers de l'espace de travail")}
              disabled={!st.storedId}
              onClick={() => { setScreen(false); setFiles(!files); }}
            >
              <Icon name="panelRight" />
            </button>
            <Menu
              label={tr("Actions de la conversation")}
              disabled={!st.liveId}
              items={[
                { label: tr("Annuler le dernier tour"), icon: "refresh", disabled: st.running, onSelect: () => void conv.undo().catch(fail) },
                { label: tr("Bifurquer dans une nouvelle session"), icon: "git", disabled: st.running, onSelect: () => void conv.branch().catch(fail) },
                {
                  label: tr("Compresser l'historique"),
                  icon: "archive",
                  disabled: st.running,
                  onSelect: () =>
                    void conv
                      .compress()
                      .then((m) => conv.note(tr("compression : {0}", m)))
                      .catch(fail),
                },
                // Le mode Code a sa barre : les changements depuis la branche de départ, à pousser.
                ...(coding ? [] : [{ label: tr("Fichiers modifiés par l'agent"), icon: "git" as const, disabled: !st.liveId, onSelect: () => { setFiles(false); setReview(true); } }]),
                { label: tr("Rechercher dans la conversation"), icon: "search", onSelect: () => window.dispatchEvent(new Event(FIND_EVENT)) },
                {
                  label: st.yolo ? tr("Redemander les accords (fin de « sans confirmation »)") : tr("Ne plus demander d'accord dans cette conversation"),
                  icon: "shield",
                  onSelect: () => void conv.setYolo(!st.yolo).catch(fail),
                },
                { kind: "separator" },
                { label: tr("Partager un lien"), icon: "link", disabled: !st.storedId || st.items.length === 0, onSelect: () => setSharing(true) },
                {
                  label: tr("Exporter (JSON)"),
                  icon: "download",
                  disabled: !st.storedId,
                  onSelect: () => st.storedId && void exportSession(st.storedId, st.title || st.storedId).catch(fail),
                },
              ]}
            />
          </div>
        </header>
        {!coding && <SessionTabs />}

        <PlanBar steps={plan.current} />
        <TurnMap items={st.items} scroller={() => scroller.current} />
        {finding && (
          <FindBar key={finding.n} root={() => scroller.current} version={st.items} initial={finding.q} onJump={() => (stick.current = false)} onClose={() => setFinding(null)} />
        )}
        <div
          className={`transcript${st.opening ? " opening" : ""}`}
          aria-busy={st.opening ? true : undefined}
          ref={scroller}
          onScroll={(e) => {
            const el = e.currentTarget;
            const gap = el.scrollHeight - el.scrollTop - el.clientHeight;
            stick.current = gap < 120 || !started.current;
            setAway(started.current && gap > Math.max(240, el.clientHeight / 2));
          }}
        >
          {st.items.length === 0 && st.opening && (
            <div className="status" role="status">
              <span className="spinner" aria-hidden="true" /> {tr("Ouverture de la conversation…")}
            </div>
          )}
          {launching && <CodeHome open={st.conn === "open"} status={code.status} onAccess={code.reload} />}
          {launching && locked && <MissingKeyNotice provider={locked} onReady={() => setProvidersRev((r) => r + 1)} />}
          {st.items.length === 0 && !st.opening && !coding && !compare && (
            <div className="empty">
              <PokeMascot base={st.conn === "closed" ? "error" : "idle"} />
              <h2>{refused ? tr("Accès refusé") : st.conn === "closed" ? tr("Connexion au serveur perdue") : tr("Par quoi commencer ?")}</h2>
              {!locked && <p className={st.conn === "closed" ? undefined : "empty-hint"} role={st.conn === "closed" ? "status" : undefined}>
                {refused
                  ? tr("Voyez la bannière en haut de la page.")
                  : st.conn === "closed"
                  ? tr("Vos conversations sont conservées par le serveur.")
                  : st.liveId
                  ? tr("Posez une question ou confiez une tâche.")
                  : <>{tr("Posez une question ou confiez une tâche.")} <Info about={tr("Par quoi commencer ?")}>{tr("La conversation s'ouvre à l'envoi. Agent et projet se choisissent sous le titre ; modèle, autonomie et effort sous la zone de saisie ; fichiers et mode plan derrière le « + ».")}{" "}<Link href="/aide/">{tr("Agent, projet, espace partagé : comment ça s'organise")}</Link></Info></>}
              </p>}
              {locked && <MissingKeyNotice provider={locked} onReady={() => setProvidersRev((r) => r + 1)} />}
              <div className="suggest" role="group" aria-label={tr("Suggestions")}>
                {!refused && !locked && suggestions.map((sg) => (
                  <button
                    key={sg.id}
                    type="button"
                    className={`suggest-chip${sg.kind === "resume" ? " resume" : ""}`}
                    onClick={() => {
                      if (sg.kind === "resume") {
                        void conv.resume(sg.sessionId, sg.title).catch(fail);
                        return;
                      }
                      setDraft(sg.text);
                      field.current?.focus();
                    }}
                  >
                    {sg.kind === "resume" && <Icon name="clock" size={13} />}
                    {sg.label}
                  </button>
                ))}
              </div>
              {st.liveId && (
                <dl className="empty-ctx">
                  <div>
                    <dt>{tr("Agent")}</dt>
                    <dd>{agentName(st.profile || "default")}</dd>
                  </div>
                  <div>
                    <dt>{tr("Projet")}</dt>
                    <dd>{st.project?.name ?? tr("Aucun")}</dd>
                  </div>
                  <div>
                    <dt>{tr("Espace partagé")}</dt>
                    <dd>{wsLabel}</dd>
                  </div>
                </dl>
              )}
            </div>
          )}
          {st.handedFrom && <p className="muted small">{tr("Conversation reprise de {0}.", st.handedFrom)}</p>}
          {blocks.map((b, i) =>
            b.kind === "tools" ? <ToolGroup key={b.id} tools={b.tools} /> : <ItemView
              session={st.storedId ?? undefined}
              key={b.item.id}
              item={b.item}
              reasoning={reasoning}
              fresh={fresh.has(b.item.id)}
              step={isStep(blocks[i + 1]) || (st.running && i === blocks.length - 1)}
              plan={b.item.kind === "tool" && b.item.name === TODO_TOOL ? { steps: plan.at.get(b.item.id) ?? [], latest: plan.lastId === b.item.id } : undefined}
              pinned={(b.item.kind === "user" || b.item.kind === "assistant") && isPinned(pins, b.item)}
              onPin={
                b.item.kind === "user" || b.item.kind === "assistant"
                  ? () => {
                      const it = b.item as { id: number; kind: "user" | "assistant"; text: string };
                      updatePins((p) => togglePin(p, { id: it.id, role: it.kind, text: it.text }));
                    }
                  : undefined
              }
              onEdit={b.item.kind === "user" && b.item.id === lastUser?.id && !st.running && live && !isCronReport(b.item.text) && !codeNotice(b.item.text) && !interviewAnswers(b.item.text) ? () => void editLast() : undefined}
              rate={b.item.kind === "assistant" && b.item.rowId !== undefined ? <RateAnswer value={ratings.get(b.item.rowId)} onRate={(r) => void rate((b.item as { rowId: number }).rowId, r).catch(fail)} onTestCase={() => void testCase((b.item as { id: number }).id)} /> : undefined}
              onRegenerate={b.item.kind === "assistant" && b.item.id === lastAssistantId && !st.running && live && lastUserText ? regenerate : undefined}
              onBranch={
                b.item.kind === "assistant" && answerRank.has(b.item.id) && !st.running
                  ? () => void conv.branchFromAnswer(answerRank.get(b.item.id) ?? 0, (b.item as { text: string }).text).catch(fail)
                  : undefined
              }
            />,
          )}
          {compare && <ComparePanel compare={compare} nameOf={(m) => shortModel(m, providers)} onKeep={(i) => conv.keepAnswer(i).then(() => void (stick.current = true), fail)} onClose={() => void closeCompare()} />}
          {!coding && !st.running && turnChanges && (
            <TurnSummary changes={turnChanges} disabled={st.running} onUndo={() => conv.undo().then(() => undefined, fail)} onOpenFiles={() => { setReview(false); setFiles(true); }} onReview={() => { setFiles(false); setReview(true); }} />
          )}
          {st.interrupted && !st.running && <RunRecovery run={st.interrupted} />}
          {st.workflow && <WorkflowPanel run={st.workflow} />}
          {st.cards.length > 0 && (
            <div className="status" role="status">
              <Mascot state="waiting" width={46} className="status-mascot" />
              {st.cards[0]?.kind === "approval" ? tr("En attente de votre accord") : st.cards[0]?.kind === "plan" ? tr("Votre validation du plan est attendue") : tr("L'assistant attend votre réponse")}
            </div>
          )}
          {st.cards.map((c, i) =>
            c.kind === "approval" ? <ApprovalView key={c.id} card={c} active={i === 0} /> : c.kind === "plan" ? <PlanReviewView key={c.id} card={c} /> : <ClarifyView key={c.id} card={c} />,
          )}
          {st.running && st.cards.length === 0 && (
            <div className="status" role="status">
              <Mascot state={runningTool ? "working" : "thinking"} width={46} className="status-mascot" />
              {runningTool && runningTool.kind === "tool" ? tr("Outil en cours : {0}", runningTool.name) : st.status || (answering ? tr("Rédaction de la réponse…") : reasoning === "hidden" ? <Thinking /> : tr("Réflexion…"))}
            </div>
          )}
          {!st.running && !st.interrupted && (outcome || unanswered) && (
            <div className="status done" role="status">
              <Mascot state={outcome && outcome !== "success" ? outcome : unanswered ? "error" : "success"} width={46} className="status-mascot" />
              {outcome === "error" || unanswered
                ? (
                    <>
                      {outcome === "error" ? tr("Le tour s'est terminé sur une erreur") : tr("Votre dernier message est resté sans réponse")}
                      {lastUserText && (
                        <button type="button" className="btn" style={{ marginLeft: 12 }} onClick={regenerate}>
                          <Icon name="refresh" size={14} />{" "}{tr("Réessayer")}
                        </button>
                      )}
                    </>
                  )
                : outcome === "tired"
                ? tr("Terminé. Le contexte est presque plein : pensez à compresser.")
                : took >= 20 ? tr("Terminé en {0}", fmtDuration(took)) : tr("Terminé")}
            </div>
          )}
          <div ref={endRef} />
        </div>

        {talk && (
          <VoiceChat
            items={st.items}
            running={st.running}
            waiting={st.cards.length > 0}
            send={(text) => ((stick.current = true), conv.send(text))}
            interrupt={stop}
            onError={(m) => conv.note(m, "error")}
            onClose={() => setTalk(false)}
          />
        )}
        <form
          hidden={talk}
          className="composer-box"
          onSubmit={(e) => {
            e.preventDefault();
            submit();
          }}
        >
          {away && (
            <button
              type="button"
              className="to-end"
              onClick={() => {
                stick.current = true;
                toEnd();
                setAway(false);
              }}
            >
              <Icon name="chevronDown" size={15} />
              {st.running ? tr("Suivre la réponse") : tr("Dernier message")}
            </button>
          )}
          {launching && code.status?.enabled && (
            <CodePicks value={pre.code ?? {}} profile={pre.profile} status={code.status} disabled={st.conn !== "open"} onChange={(d) => conv.setDraft({ code: d })} />
          )}
          {coding && live && st.code && st.storedId && (
            <CodeBar key={st.storedId} id={st.storedId} info={st.code} title={st.title} running={st.running} onEnded={() => conv.startDraft()} />
          )}
          <div className={`composer-card${st.running ? " running" : ""}`}>
            <span className="composer-run" aria-hidden="true" />
            <FanBurst on={fanNow} />
            {st.fanRun && (
              <FanPanel
                run={st.fanRun}
                onPause={(paused) => void conv.call("fan_out.pause", { run_id: st.fanRun!.run_id, paused }).catch(fail)}
                onStop={() => void conv.call("fan_out.stop", { run_id: st.fanRun!.run_id }).catch(fail)}
                onStopAgent={(subagent_id) => void conv.call("subagent.interrupt", { subagent_id }).catch(fail)}
                onTail={(subagent_id) => conv.call("subagent.tail", { subagent_id }) as Promise<FanTail>}
                onClose={() => conv.closeFan()}
              />
            )}
            <SubagentBar tasks={st.subagents ?? []} onOpen={openFollow} />
            <QueueBar
              items={queue}
              paused={paused}
              running={st.running}
              onRemove={(id) => setQueue((q) => removeQ(q, id))}
              onUp={(id) => setQueue((q) => moveQ(q, id, -1))}
              onNow={(id) => {
                patchQueue((w) => ({ items: promote(w.items, id), paused: false }));
                if (st.running) void conv.interrupt();
              }}
              onResume={() => setPaused(false)}
              onClear={() => setQueue(() => [])}
            />
            {picks && !compare && <CompareBar models={compareModels} picks={picks} onChange={setPicks} onClose={() => setPicks(null)} />}
            {compare && <p className="cmp-wait" role="status">{tr("Gardez une réponse pour continuer.")}</p>}
            <AttachStrip items={attach.items} notice={attach.notice} visionHint={!!modelDetail && !modelDetail.supports_vision} onRemove={attach.remove} />
            {slash && <SlashMenu list={sList} index={Math.min(mIdx, Math.max(sList.length - 1, 0))} onPick={pickSlash} />}
            {mention && <MentionMenu query={mention.query} agents={mAgents} sessions={mSessions ?? []} index={mIdx} onPick={pickMention} />}
            <textarea
              ref={field}
              value={draft}
              rows={1}
              enterKeyHint={touch ? "enter" : "send"}
              placeholder={st.conn === "open" ? (st.running ? tr("Écrire la suite : elle partira à la fin du tour") : launching ? tr("Lancez une session de code") : tr("Écrire un message…")) : tr("Hors ligne : ce que vous écrivez est conservé")}
              aria-label={tr("Message")}
              onChange={(e) => {
                setDraft(e.target.value);
                setCaret(e.target.selectionStart);
                setMIdx(0);
              }}
              onSelect={(e) => setCaret(e.currentTarget.selectionStart)}
              onBlur={() => setCaret(-1)}
              onPaste={(e) => {
                // Une image collée (capture d'écran) se joint ; le texte collé reste du texte.
                const files = Array.from(e.clipboardData.files).filter((f) => f.type.startsWith("image/"));
                if (files.length > 0) {
                  e.preventDefault();
                  attach.add(files);
                }
              }}
              onKeyDown={(e) => {
                if (slash && sList.length > 0) {
                  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                    e.preventDefault();
                    setMIdx((i) => (i + (e.key === "ArrowDown" ? 1 : sList.length - 1)) % sList.length);
                    return;
                  }
                  const chosen = sList[Math.min(mIdx, sList.length - 1)]!;
                  // Le nom est déjà tapé en entier : Entrée l'exécute au lieu de le re-proposer.
                  if ((e.key === "Tab" || (e.key === "Enter" && chosen.name !== slash.query)) && !e.nativeEvent.isComposing) {
                    e.preventDefault();
                    pickSlash(chosen);
                    return;
                  }
                  if (e.key === "Escape") {
                    e.preventDefault();
                    setCaret(-1);
                    return;
                  }
                }
                if (mention && mList.length > 0) {
                  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                    e.preventDefault();
                    setMIdx((i) => (i + (e.key === "ArrowDown" ? 1 : mList.length - 1)) % mList.length);
                    return;
                  }
                  if ((e.key === "Enter" || e.key === "Tab") && !e.nativeEvent.isComposing) {
                    e.preventDefault();
                    pickMention(mList[Math.min(mIdx, mList.length - 1)]!);
                    return;
                  }
                  if (e.key === "Escape") {
                    e.preventDefault();
                    setCaret(-1);
                    return;
                  }
                }
                if (e.key === "Escape" && st.running && !e.nativeEvent.isComposing) {
                  e.preventDefault();
                  stop();
                  return;
                }
                // Flèche haut dans un champ vide : le dernier message envoyé, puis les précédents ; flèche bas : retour.
                if ((e.key === "ArrowUp" || e.key === "ArrowDown") && !e.shiftKey && !e.altKey && !e.ctrlKey && !e.metaKey) {
                  const sent = sentMessages(st.items);
                  const at = draft === "" ? sent.length : draft === sent[recalled.current] ? recalled.current : -1;
                  const to = e.key === "ArrowUp" ? at - 1 : at + 1;
                  if (at >= 0 && to >= 0 && to <= sent.length && (draft !== "" || e.key === "ArrowUp")) {
                    e.preventDefault();
                    recalled.current = to;
                    setDraft(sent[to] ?? "");
                    return;
                  }
                }
                if (sendsOnEnter(e, touch)) {
                  e.preventDefault();
                  submit();
                }
              }}
            />
            <div className="composer-bar">
              {/* Trois portes d'entrée : un fichier quelconque ; une image (filtrée : sur iPhone, un HEIC est alors converti en JPEG) ;
                  l'appareil photo (téléphone). Tous passent par la même pièce jointe. */}
              {[
                { ref: picker, accept: undefined, capture: undefined },
                { ref: imagePicker, accept: IMAGE_TYPES.join(","), capture: undefined },
                { ref: cameraPicker, accept: "image/*", capture: "environment" as const },
              ].map((f, i) => (
                <input
                  key={i}
                  ref={f.ref}
                  type="file"
                  multiple={!f.capture}
                  accept={f.accept}
                  capture={f.capture}
                  hidden
                  onChange={(e) => {
                    attach.add(Array.from(e.target.files ?? []));
                    e.target.value = "";
                  }}
                />
              ))}
              <PlusMenu title={tr("Ajouter : photo, image, fichier, mode plan")}>
                {(close) => (
                  <>
                    {touch ? (
                      <>
                        <PlusItem
                          icon="camera"
                          label={tr("Prendre une photo")}
                          onClick={() => {
                            close();
                            cameraPicker.current?.click();
                          }}
                        />
                        <PlusItem
                          icon="image"
                          label={tr("Photothèque")}
                          hint={tr("Photos et captures de l'appareil")}
                          onClick={() => {
                            close();
                            imagePicker.current?.click();
                          }}
                        />
                      </>
                    ) : (
                      <PlusItem
                        icon="image"
                        label={tr("Joindre une image")}
                        hint={tr("PNG, JPEG, GIF ou WebP ; ou collez une capture")}
                        onClick={() => {
                          close();
                          imagePicker.current?.click();
                        }}
                      />
                    )}
                    <PlusItem
                      icon="paperclip"
                      label={tr("Joindre un fichier")}
                      hint={touch ? tr("Documents, code, texte…") : tr("Documents, code, texte… ; ou déposez-les ici")}
                      onClick={() => {
                        close();
                        picker.current?.click();
                      }}
                    />
                    <div className="plus-sep" />
                    {!coding && compareModels.length >= COMPARE_MIN && (
                      <PlusItem
                        icon="columns"
                        label={tr("Comparer des modèles")}
                        hint={tr("Une question, deux ou trois réponses côte à côte")}
                        disabled={st.running || !!compare}
                        onClick={() => {
                          close();
                          setPicks(firstPicks(compareModels, modelDetail?.id ?? barModel, lastPicks(localStorage)));
                          field.current?.focus();
                        }}
                      />
                    )}
                    <PlusItem
                      icon="brain"
                      label={tr("Apprendre de cette conversation")}
                      hint={tr("Mémoriser ce qui compte, créer un skill")}
                      disabled={!live || st.running}
                      onClick={() => {
                        close();
                        runNative("apprendre", "");
                      }}
                    />
                    {!coding && apps.length > 0 && (
                      <PlusItem
                        icon="screen"
                        label={tr("Montrer une tâche")}
                        hint={tr("Faites-la vous-même : neo en fait un skill")}
                        disabled={st.running}
                        onClick={() => {
                          close();
                          showBorn.current = !st.storedId;
                          void conv.ensure().catch(fail);
                          setFiles(false);
                          setReview(false);
                          setShowTask(true);
                          setScreen(true);
                        }}
                      />
                    )}
                    <PlusItem
                      icon="file"
                      label={tr("Mode plan")}
                      checked={barPlanMode}
                      disabled={st.running}
                      title={tr("Mode plan : l'agent explore en lecture seule puis vous soumet un plan ; il n'agit qu'après votre approbation.")}
                      onClick={togglePlanMode}
                    />
                    <PlusItem
                      icon="kanban"
                      label={tr("Valider le plan")}
                      checked={barPlanReview}
                      disabled={st.running}
                      title={tr("Valider le plan : quand l'agent écrit son plan, vous le relisez (et le modifiez) avant qu'il l'exécute. Désactivé : plan validé d'office.")}
                      onClick={togglePlanReview}
                    />
                    {live && st.workspaceName && (
                      <>
                        <div className="plus-sep" />
                        <PlusItem
                          icon="folder"
                          label={st.workspaceName}
                          title={tr("Ouvrir les fichiers de l'espace partagé {0}", st.workspaceName)}
                          onClick={() => {
                            close();
                            setFiles(true);
                          }}
                        />
                      </>
                    )}
                  </>
                )}
              </PlusMenu>
              <SettingsMenu
                label={shortModel(barModel, providers) || "—"}
                effort={effortPill}
                fast={barFast}
                fan={fanNow ? (barFan ? tr("Mode {0}", FAN_NAME) : tr("Mode {0} pour ce message", FAN_NAME)) : undefined}
                alert={barApproval === "off" ? tr("Autonomie : libre") : undefined}
                title={tr("Réglages du modèle : modèle, effort, vitesse, autonomie")}
              >
                {() => (
                  <>
                    <PlusRow label={tr("Modèle")}>
                      <ModelPicker model={barModel} providers={providers} disabled={st.running || (live && !st.model)} onChange={handleModelChange} />
                    </PlusRow>
                    <PlusRow label={tr("Effort")}>
                      <EffortGauge value={barEffort} disabled={st.running} levels={modelDetail?.effort_levels} auto={modelDetail?.effort_auto} onChange={(v) => setKey("reasoning_effort", v)} />
                    </PlusRow>
                    {fanLimits && <FanToggle on={barFan} limits={fanLimits} disabled={st.running} onChange={setFan} />}
                    <PlusRow label={tr("Vitesse")}>
                      <BarSelect
                        label={tr("Vitesse")}
                        title={tr("Mode rapide : palier de service prioritaire, si le modèle en déclare un (fast_tier)")}
                        value={barFast ? "fast" : "normal"}
                        disabled={st.running}
                        options={SPEEDS}
                        onChange={setFast}
                      />
                    </PlusRow>
                    <PlusRow label={tr("Autonomie")}>
                      <BarSelect label={tr("Autonomie")} title={APPROVAL_HELP} value={barApproval} disabled={st.running} options={APPROVAL_LEVELS} onChange={(v) => setKey("approval_mode", v)} />
                    </PlusRow>
                  </>
                )}
              </SettingsMenu>
              {live && st.dataLevel && (
                <span className="data-level" title={tr("Seuls les modèles autorisés à recevoir ces données sont proposés (niveaux fixés par un administrateur)")}>
                  <Icon name="shield" size={13} /> {st.dataLevel === "confidential" ? tr("Données confidentielles") : tr("Données internes")}
                </span>
              )}
              <span className="bar-spacer" />
              <DictateButton draft={draft} setDraft={setDraft} onError={fail} disabled={st.conn !== "open"} />
              {st.running && (draft.trim() !== "" || attach.ready.length > 0) && (
                <button type="submit" className="send queue" aria-label={tr("Mettre en file d'attente")} title={tr("Mettre en file d'attente (Entrée) : part à la fin du tour")}>
                  <Icon name="plus" size={18} />
                </button>
              )}
              {talkable && connected && !compare && !st.running && !st.opening && !coding && queue.length === 0 && !draft.trim() && attach.ready.length === 0 && !attach.busy ? (
                <button type="button" className="send talk" data-tour="voice-chat" aria-label={tr("Conversation vocale")} title={tr("Conversation vocale")} onClick={() => setTalk(true)}>
                  <Icon name="wave" size={18} />
                </button>
              ) : (
                <button
                  type={st.running ? "button" : "submit"}
                  className={`send${st.running ? " stop" : ""}`}
                  aria-label={st.running ? tr("Arrêter") : tr("Envoyer")}
                  title={st.running ? tr("Arrêter") : tr("Envoyer (Entrée)")}
                  disabled={!st.running && (!!compare || (!draft.trim() && attach.ready.length === 0) || attach.busy || st.conn !== "open" || (launching && !draftReady(pre.code)))}
                  onClick={st.running ? stop : undefined}
                >
                  <Icon name="arrowUp" size={18} className="send-ico go" />
                  <Icon name="stop" size={16} className="send-ico halt" />
                </button>
              )}
            </div>
          </div>
        </form>
      </section>
      {review && st.liveId && <SessionChanges disabled={st.running} onClose={() => setReview(false)} />}
      {dialogs}
        {sharing && st.storedId && <ShareDialog session={st.storedId} onClose={() => setSharing(false)} />}
      {files && st.storedId && <WorkspacePanel storedId={st.storedId} name={wsLabel} onClose={() => setFiles(false)} />}
      {followed !== undefined && st.liveId && <SubagentsPanel tasks={st.subagents ?? []} open={followed} onOpen={setFollow} onClose={() => setFollow(undefined)} />}
      {screen && !files && !review && followed === undefined && st.liveId && <ScreenPanel liveId={st.liveId} running={st.running} apps={apps} show={showTask} send={(text) => ((stick.current = true), conv.send(text))} onClose={() => setScreen(false)} />}
      {artifact && !files && !review && !screen && followed === undefined && <ArtifactPanel id={artifact} refreshKey={artifactRev} onClose={() => setArtifact(null)} />}
    </div>
    </FileLinks.Provider>
  );
}
