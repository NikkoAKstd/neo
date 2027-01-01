"use client";

import { agentName } from "@/lib/agentName";
import { nbsp, tr } from "@/lib/i18n";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useCallback, useEffect, useRef, useState, useId, type ReactNode } from "react";
import { useRatings } from "@/lib/ratings";
import { RateAnswer } from "./RateAnswer";
import { ApprovalView, ClarifyView } from "./Cards";
import { PlanReviewView } from "./PlanReview";
import { Markdown } from "./Markdown";
import { ToolGroup, ToolView } from "./ToolView";
import { Icon, Mascot } from "./Icon";
import { groupItems } from "@/lib/toolgroups";
import { errorText } from "@/lib/rpc";
import { sendsOnEnter } from "@/lib/enter";
import { useDraft } from "@/lib/useDraft";
import { mayLeave, useUnsaved } from "@/lib/useUnsaved";
import { useTouch } from "@/lib/useMobile";
import { ConversationScope, useConv, useConvState, useSharedConversation } from "@/lib/useConversation";
import type { Item } from "@/lib/conversation";
import {
  STATUS_LABEL,
  closeOracleWork,
  excerpt,
  oracleBrief,
  oracleNight,
  oracleStatus,
  newOracleConversation,
  reportSummary,
  saveOracleNotes,
  saveOracleSettings,
  systemMessage,
  workGroups,
  type OracleSettings,
  type OracleStatus,
  type OracleWork,
} from "@/lib/oracle";
import { profiles, type Profile } from "@/lib/settings";
import { Info } from "./Info";
import { OracleDay } from "./OracleDay";

const POLL_MS = 5000;

/** Un message de la conversation d'Oracle : les rapports et le brief, posés par le serveur, sont repliés. */
function OracleItem({ item, rate }: { item: Item; rate?: ReactNode }) {
  if (item.kind === "user") {
    const sys = systemMessage(item.text);
    if (sys) {
      return (
        <details className={`oracle-fold ${sys.kind}`}>
          <summary>
            <Icon name={sys.kind === "brief" ? "sun" : "check"} size={14} />
            {sys.kind === "brief" ? tr("Brief du matin · {0}", sys.day) : reportSummary(sys.heads)}
          </summary>
          <div className="oracle-fold-body">
            <Markdown text={item.text} />
          </div>
        </details>
      );
    }
    return (
      <div className="msg user">
        <div className="bubble">{item.text}</div>
      </div>
    );
  }
  if (item.kind === "assistant") {
    return (
      <div className="msg assistant">
        {item.text && <Markdown text={item.text} />}
        {item.streaming && <span className="caret" aria-hidden />}
        {!item.streaming && rate && <div className="msg-actions">{rate}</div>}
      </div>
    );
  }
  if (item.kind === "tool") return <ToolView tool={item} />;
  return <div className={`note ${item.level}`}>{item.text}</div>;
}

/** Une réponse est la dernière de son tour quand rien d'autre de l'agent ne la suit. */
const endsTurn = (next?: ReturnType<typeof groupItems>[number]) => !next || (next.kind !== "tools" && next.item.kind === "user");

/** La conversation : transcript, cartes en attente et zone de saisie. Vit dans la portée de la conversation d'Oracle. */
function OracleChat({ sessionId, onTurnEnd }: { sessionId: string; onTurnEnd: () => void }) {
  const conv = useConv();
  const st = useConvState();
  const [ratings, rate] = useRatings(st.storedId, st.conn === "open");
  const touch = useTouch();
  // Gardé dans le navigateur : quitter la page (ou une nouvelle conversation d'Oracle) ne perd pas ce qu'on tapait.
  const [draft, setDraft] = useDraft("oracle");
  const latest = useRef(draft);
  latest.current = draft;
  const stick = useRef(true);
  const box = useRef<HTMLTextAreaElement>(null);
  const [err, setErr] = useState("");
  const endRef = useRef<HTMLDivElement>(null);
  const wasRunning = useRef(false);

  // Reprise de la conversation une fois le socket ouvert (et de nouveau après une coupure ou une nouvelle conversation).
  useEffect(() => {
    if (st.conn !== "open" || st.storedId === sessionId) return;
    setErr("");
    void conv.resume(sessionId, "Oracle").catch((e: unknown) => setErr(errorText(e)));
  }, [conv, sessionId, st.storedId, st.conn]);

  // Fin d'un tour : le transcript est relu (les rapports et le brief, posés par le serveur, y apparaissent) et le
  // tableau du travail est rafraîchi.
  useEffect(() => {
    if (wasRunning.current && !st.running) {
      onTurnEnd();
      void conv.resume(sessionId, "Oracle").catch(() => undefined);
    }
    wasRunning.current = st.running;
  }, [st.running, conv, sessionId, onTurnEnd]);

  useEffect(() => {
    // Suit la réponse pendant qu'elle s'écrit, sauf si la personne relit plus haut.
    if (stick.current) endRef.current?.scrollIntoView({ block: "end" });
  }, [st.items, st.cards.length]);

  const send = () => {
    const text = draft.trim();
    if (!text || st.running) return;
    setDraft("");
    setErr("");
    stick.current = true;
    // Refusé, rien n'est perdu : le texte revient, devant ce qui a pu être tapé depuis (le fil, lui, est relu du serveur).
    const back = (why: string) => {
      setErr(why);
      setDraft(latest.current.trim() ? `${text}\n${latest.current}` : text);
    };
    void conv.send(text).then(
      (sent) => void (sent || back(tr("Message non envoyé : il est revenu dans le champ."))),
      (e: unknown) => back(tr("Message non envoyé : {0}", errorText(e))),
    );
  };

  const blocks = groupItems(st.items);
  return (
    <>
      <div
        className="transcript"
        aria-live="polite"
        onScroll={(e) => {
          const el = e.currentTarget;
          stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 120;
        }}
      >
        {st.items.length === 0 && (
          <div className="empty">
            <Mascot state="idle" width={88} />
            <h2>{tr("Que voulez-vous faire ?")}</h2>
            <p>{tr("Dites-le simplement, Oracle s'occupe du reste.")}</p>
          </div>
        )}
        {blocks.map((b, i) => (b.kind === "tools" ? <ToolGroup key={b.id} tools={b.tools} /> : <OracleItem key={b.item.id} item={b.item} rate={b.item.kind === "assistant" && b.item.rowId !== undefined && endsTurn(blocks[i + 1]) ? <RateAnswer value={ratings.get(b.item.rowId)} onRate={(r) => void rate((b.item as { rowId: number }).rowId, r).catch((e) => setErr(errorText(e)))} /> : undefined} />))}
        {st.cards.map((c, i) =>
          c.kind === "approval" ? <ApprovalView key={c.id} card={c} active={i === 0} /> : c.kind === "plan" ? <PlanReviewView key={c.id} card={c} /> : <ClarifyView key={c.id} card={c} />,
        )}
        {st.running && st.cards.length === 0 && (
          <div className="status" role="status">
            <Mascot state="thinking" width={46} className="status-mascot" />
            {st.status || tr("Oracle réfléchit…")}
          </div>
        )}
        {err && <div className="note error">{err}</div>}
        <div ref={endRef} />
      </div>
      <form
        className="composer-box"
        onSubmit={(e) => {
          e.preventDefault();
          send();
        }}
      >
        <div className={`composer-card${st.running ? " running" : ""}`}>
          <span className="composer-run" aria-hidden="true" />
          <textarea
            ref={box}
            value={draft}
            rows={1}
            enterKeyHint={touch ? "enter" : "send"}
            aria-label={tr("Message à Oracle")}
            placeholder={st.running ? tr("Oracle répond…") : tr("Écrire à Oracle…")}
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              if (sendsOnEnter(e, touch)) {
                e.preventDefault();
                send();
              } else if (e.key === "Escape" && st.running) {
                e.preventDefault();
                void conv.interrupt();
              } else if (e.key === "ArrowUp" && !draft) {
                // Comme dans une conversation : champ vide, flèche haut reprend son dernier message.
                const last = [...st.items].reverse().find((it) => it.kind === "user" && !systemMessage(it.text));
                if (last?.kind === "user") {
                  e.preventDefault();
                  setDraft(last.text);
                }
              }
            }}
          />
          <div className="composer-bar">
            <span className="grow" />
            {st.running ? (
              <button type="button" className="send stop" aria-label={tr("Arrêter")} title={tr("Arrêter")} onClick={() => void conv.interrupt()}>
                <Icon name="stop" size={14} />
              </button>
            ) : (
              <button type="submit" className="send" aria-label={tr("Envoyer")} title={tr("Envoyer (Entrée)")} disabled={!draft.trim()}>
                <Icon name="arrowUp" size={17} />
              </button>
            )}
          </div>
        </div>
      </form>
    </>
  );
}

/** Une carte du panneau Travail. */
function WorkCard({ w, onOpen, onClose }: { w: OracleWork; onOpen: () => void; onClose: () => void }) {
  return (
    <article className={`oracle-work ${w.status}`}>
      <div className="oracle-work-head">
        <strong>{w.title}</strong>
        <span className={`pill oracle-${w.status}`}>{STATUS_LABEL[w.status]}</span>
      </div>
      <div className="muted small">
        {w.project ?? tr("Sans projet")} · {w.created ? tr("nouvelle session") : tr("session reprise")}{" "}{tr("· tour")}{" "}{w.rounds}
      </div>
      {w.report && w.status !== "running" && <p className="oracle-work-report" data-content>{nbsp(excerpt(w.report))}</p>}
      <div className="oracle-work-actions">
        <button type="button" className="btn" onClick={onOpen}>
          {tr("Ouvrir")}
        </button>
        <button type="button" className="btn ghost" onClick={onClose} title={tr("Clore ce travail")}>
          <Icon name="check" size={14} />{" "}{tr("Terminé")}
        </button>
      </div>
    </article>
  );
}

function Toggle({ label, help, on, onChange }: { label: string; help: string; on: boolean; onChange: (v: boolean) => void }) {
  return (
    <div className="oracle-toggle">
      <div>
        <span className="label-row"><span>{label}</span><Info about={label}>{help}</Info></span>
      </div>
      <button type="button" role="switch" aria-checked={on} aria-label={label} className={`switch${on ? " on" : ""}`} onClick={() => onChange(!on)}>
        <span />
      </button>
    </div>
  );
}

function AgentSelect({ label, help, value, offer, agents, onChange }: { label: string; help: string; value: string; offer?: string; agents: Profile[]; onChange: (name: string) => void }) {
  const id = useId();
  // L'agent réglé (et `offer`, créé à la demande) reste proposé même absent de la liste.
  const missing = [...new Set([value, offer ?? value])].filter((n) => !agents.some((a) => a.name === n));
  return (
    <div className="field">
      <span className="label-row"><label htmlFor={id}>{label}</label><Info about={label}>{help}</Info></span>
      <select id={id} className="input" value={value} onChange={(e) => onChange(e.target.value)}>
        {missing.map((n) => (
          <option key={n} value={n}>{agentName(n)}</option>
        ))}
        {agents.map((a) => (
          <option key={a.name} value={a.name}>{agentName(a.name, a.display_name)}</option>
        ))}
      </select>
    </div>
  );
}

/** Réglages d'Oracle, ses notes et les actions immédiates (brief, passe de nuit). */
function SettingsPanel({ status, onSaved, onClose }: { status: OracleStatus; onSaved: () => void; onClose: () => void }) {
  const [s, setS] = useState<OracleSettings>(status.settings);
  const [notes, setNotes] = useState(status.notes);
  const [msg, setMsg] = useState("");
  const [bad, setBad] = useState("");
  const [agents, setAgents] = useState<Profile[]>([]);
  useEffect(() => {
    profiles().then(setAgents, (e: unknown) => setBad(errorText(e)));
  }, []);
  useUnsaved(notes !== status.notes);
  const save = (patch: Partial<OracleSettings>) => {
    const before = s;
    setS((cur) => ({ ...cur, ...patch }));
    setMsg("");
    setBad("");
    saveOracleSettings(patch).then(onSaved, (e: unknown) => {
      // Refusé : l'interrupteur revient à ce que le serveur a vraiment.
      setS((cur) => ({ ...cur, ...Object.fromEntries(Object.keys(patch).map((k) => [k, before[k as keyof OracleSettings]])) }));
      setBad(errorText(e));
    });
  };
  // L'heure s'enregistre en quittant le champ : à chaque chiffre tapé, elle vaudrait une autre heure.
  const saveTime = (key: "brief_time" | "night_time") => () => s[key] !== status.settings[key] && save({ [key]: s[key] });
  const act = (p: Promise<unknown>, ok: string) => p.then(() => (setMsg(ok), onSaved()), (e: unknown) => (setMsg(""), setBad(errorText(e))));
  return (
    <aside className="drawer oracle-settings" aria-label={tr("Réglages d'Oracle")}>
      <div className="page-head">
        <h3 className="drawer-title" aria-level={2}>{tr("Réglages d'Oracle")}</h3>
        <button type="button" className="icon-btn" aria-label={tr("Fermer les réglages")} onClick={() => void mayLeave().then((ok) => ok && onClose())}>
          <Icon name="close" size={16} />
        </button>
      </div>
      <Toggle label={tr("Demander d'abord")} help={tr("Avant de publier, payer, supprimer ou écrire à quelqu'un, Oracle attend votre oui.")} on={s.ask_first} onChange={(v) => save({ ask_first: v })} />
      <Toggle label={tr("Reprendre les sessions existantes")} help={tr("Un travail sur un sujet déjà traité va dans une session récente de ce sujet.")} on={s.continue_sessions} onChange={(v) => save({ continue_sessions: v })} />
      <Toggle label={tr("Archiver les sessions terminées")} help={tr("À la clôture, les sessions ouvertes par Oracle où vous n'avez pas écrit vont aux archives.")} on={s.archive_done} onChange={(v) => save({ archive_done: v })} />
      <Toggle label={tr("Nouvelle conversation chaque matin")} help={tr("Chaque jour commence par une conversation neuve et le brief.")} on={s.daily_reset} onChange={(v) => save({ daily_reset: v })} />
      <AgentSelect label={tr("Agent d'Oracle")} help={tr("Sa personnalité et son modèle, pour la conversation, le brief et la passe de nuit.")} value={s.profile} offer="oracle" agents={agents} onChange={(v) => save({ profile: v })} />
      <p className="small">
        <Link href={`/agents/?name=${encodeURIComponent(s.profile)}`}>{tr("Modifier cet agent")}</Link>
      </p>
      <AgentSelect label={tr("Agent de travail")} help={tr("Les projets et les sessions qu'Oracle consulte et ouvre, avec les droits de cet agent.")} value={s.work_profile} agents={agents} onChange={(v) => save({ work_profile: v })} />
      <div className="oracle-times">
        <label className="field">
          <span>{tr("Brief du matin")}</span>
          <input className="input" type="time" value={s.brief_time} onChange={(e) => setS({ ...s, brief_time: e.target.value })} onBlur={saveTime("brief_time")} onKeyDown={(e) => e.key === "Enter" && saveTime("brief_time")()} />
        </label>
        <label className="field">
          <span>{tr("Passe de nuit")}</span>
          <input className="input" type="time" value={s.night_time} onChange={(e) => setS({ ...s, night_time: e.target.value })} onBlur={saveTime("night_time")} onKeyDown={(e) => e.key === "Enter" && saveTime("night_time")()} />
        </label>
      </div>
      <p className="muted small">{tr("Fuseau :")}{" "}{s.timezone || tr("celui du serveur")} <Info about={tr("Brief du matin")}>{tr("Une heure vide désactive le brief ou la passe de nuit.")}</Info></p>
      <OracleDay sources={status.sources} onSaved={onSaved} />
      {status.sources.mail && (
        <Toggle label={tr("Préparer des brouillons")} help={tr("Oracle dépose ses réponses dans les brouillons de votre boîte. Il n'envoie jamais rien : vous relisez et vous envoyez. Une nouvelle conversation s'ouvre.")} on={s.mail_drafts} onChange={(v) => save({ mail_drafts: v })} />
      )}
      <div className="oracle-row">
        <button type="button" className="btn" onClick={() => void act(oracleBrief(), tr("Brief lancé."))}>
          <Icon name="sun" size={14} />{" "}{tr("Brief maintenant")}
        </button>
        <button type="button" className="btn" onClick={() => void act(oracleNight(), tr("Passe de nuit lancée."))}>
          <Icon name="moon" size={14} />{" "}{tr("Passe de nuit maintenant")}
        </button>
      </div>
      <label className="field">
        <span>{tr("Notes d'Oracle (sa mémoire d'une conversation à l'autre)")}</span>
        <textarea className="input" rows={8} value={notes} onChange={(e) => setNotes(e.target.value)} />
      </label>
      <div className="oracle-row">
        <button type="button" className="btn" disabled={notes === status.notes} onClick={() => void act(saveOracleNotes(notes), tr("Notes enregistrées."))}>
          {tr("Enregistrer les notes")}
        </button>
        <button type="button" className="btn danger" onClick={() => save({ enabled: false })}>
          {tr("Désactiver Oracle")}
        </button>
      </div>
      {msg && <p className="muted small" role="status">{msg}</p>}
      {bad && <p className="error small" role="alert">{bad}</p>}
    </aside>
  );
}

export function Oracle() {
  const router = useRouter();
  const main = useConv();
  const oracleConv = useSharedConversation();
  const [status, setStatus] = useState<OracleStatus | null>(null);
  const [err, setErr] = useState("");
  // The board is open beside the conversation on a wide screen; on a phone it would take half of it.
  const [showWork, setShowWork] = useState(() => typeof window === "undefined" || !window.matchMedia?.("(max-width: 760px)").matches);
  const [settings, setSettings] = useState(false);

  const load = useCallback(() => {
    oracleStatus()
      .then((s) => (setStatus(s), setErr("")))
      .catch((e: unknown) => setErr(errorText(e)));
  }, []);

  useEffect(() => {
    load();
    const t = setInterval(() => !document.hidden && load(), POLL_MS);
    return () => clearInterval(t);
  }, [load]);

  const open = (w: OracleWork) => {
    void main
      .resume(w.session_id, w.title)
      .then(() => router.push("/"))
      .catch((e: unknown) => setErr(errorText(e)));
  };
  const close = (w: OracleWork) => void closeOracleWork(w.id).then(load, (e: unknown) => setErr(errorText(e)));

  if (!status) {
    return (
      <section className="page">
        {err ? <div className="note error">{err}</div> : <p className="muted">{tr("Chargement…")}</p>}
      </section>
    );
  }

  if (!status.settings.enabled) {
    return (
      <section className="page">
        <div className="empty">
          <Mascot state="idle" width={96} />
          <h1>{tr("Oracle")}</h1>
          <p>
            {tr("Un seul assistant à qui parler.")}{" "}
            <Info about={tr("Oracle")}>{tr("Un seul assistant à qui parler : vous dites ce que vous voulez, Oracle choisit le projet, confie le travail à des sessions, récupère leurs réponses et vous les rapporte. Brief chaque matin, notes tenues à jour chaque nuit.")}</Info>
          </p>
          <button type="button" className="btn primary" onClick={() => void saveOracleSettings({ enabled: true }).then(load, (e: unknown) => setErr(errorText(e)))}>
            {tr("Activer Oracle")}
          </button>
          {err && <div className="note error">{err}</div>}
        </div>
      </section>
    );
  }

  const groups = workGroups(status.work);
  const openCount = status.work.filter((w) => w.status !== "done").length;
  const waiting = groups[0]!.items.length;
  return (
    <div className="page-layout oracle">
      <section className="chat oracle-chat" aria-label={tr("Conversation avec Oracle")}>
        <header className="chat-head">
          <div className="chat-heading">
            <h1 className="chat-title">{tr("Oracle")}</h1>
            <div className="chat-sub">
              <span>{status.running ? tr("répond…") : tr("à votre écoute")}</span>
              <span className="sep">·</span>
              <span>{tr("agent")}{" "}{agentName(status.settings.profile)}</span>
              <span className="sep">·</span>
              <span>{tr("travaille dans")}{" "}{agentName(status.settings.work_profile)}</span>
              {waiting > 0 && (
                <>
                  <span className="sep">·</span>
                  <span className="oracle-attn">{waiting}{" "}{tr("en attente de vous")}</span>
                </>
              )}
            </div>
          </div>
          <div className="chat-meta">
            <button type="button" className="btn ghost" onClick={() => void newOracleConversation().then(load, (e: unknown) => setErr(errorText(e)))} title={tr("Repartir d'un contexte vide : le travail en cours continue de rapporter")}>
              <Icon name="plus" size={14} />{" "}{tr("Nouvelle conversation")}
            </button>
            <button type="button" className={`icon-btn${showWork ? " on" : ""}`} aria-pressed={showWork} aria-label={tr("Travail confié")} title={tr("Travail confié")} onClick={() => setShowWork((v) => !v)}>
              <Icon name="kanban" size={16} />
            </button>
            <button type="button" className={`icon-btn${settings ? " on" : ""}`} aria-pressed={settings} aria-label={tr("Réglages d'Oracle")} title={tr("Réglages d'Oracle")} onClick={() => (settings ? void mayLeave().then((ok) => ok && setSettings(false)) : setSettings(true))}>
              <Icon name="gear" size={16} />
            </button>
          </div>
        </header>
        {status.error && <div className="note error" role="alert">{status.error}</div>}
        {err && <div className="note error">{err}</div>}
        {status.session_id && (
          <ConversationScope conv={oracleConv}>
            <OracleChat sessionId={status.session_id} onTurnEnd={load} />
          </ConversationScope>
        )}
      </section>
      {settings ? (
        <SettingsPanel status={status} onSaved={load} onClose={() => setSettings(false)} />
      ) : (
        showWork && (
          <aside className="drawer oracle-board" aria-label={tr("Travail confié")}>
            <h2 className="drawer-title">
              {tr("Travail")}{" "}<span className="badge">{openCount}</span>
            </h2>
            {openCount === 0 && <p className="muted small">{tr("Rien en cours. Ce qu'Oracle confie à des sessions apparaîtra ici.")}</p>}
            {groups.map(
              (g) =>
                g.items.length > 0 && (
                  <section key={g.key} className="oracle-group">
                    <h4 aria-level={3}>{g.label}</h4>
                    {g.items.map((w) => (
                      <WorkCard key={w.id} w={w} onOpen={() => open(w)} onClose={() => close(w)} />
                    ))}
                  </section>
                ),
            )}
          </aside>
        )
      )}
    </div>
  );
}
