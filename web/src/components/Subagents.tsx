"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { fmtDuration } from "@/lib/duration";
import { tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { addPage, nextFrom, readTask, stepItems, type StepsPage, type SubStep, type SubTask } from "@/lib/subagents";
import { useConv } from "@/lib/useConversation";
import { Icon } from "./Icon";
import { Markdown } from "./Markdown";
import { ToolView } from "./ToolView";

const WORDS: Record<SubTask["status"], string> = {
  running: tr("au travail"),
  completed: tr("terminé"),
  failed: tr("échec"),
  error: tr("erreur interne"),
  timeout: tr("temps écoulé"),
  interrupted: tr("interrompu"),
};

/** Les secondes qui passent, tant qu'un sous-agent travaille. */
function useNow(on: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!on) return;
    setNow(Date.now());
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, [on]);
  return now;
}

const seconds = (t: SubTask, now: number): number => Math.max(0, (t.endedAt ?? now) - t.startedAt) / 1000;
const tools = (t: SubTask): string => (t.toolCount === 0 ? tr("aucun outil") : t.toolCount === 1 ? tr("1 outil") : tr("{0} outils", t.toolCount));

function Mark({ status }: { status: SubTask["status"] }) {
  if (status === "running") return <span className="spinner" aria-hidden="true" />;
  return <Icon name={status === "completed" ? "check" : "alert"} size={15} className={`sub-mark ${status === "completed" ? "ok" : "ko"}`} />;
}

/** Au-dessus du message, tant que des sous-agents travaillent : combien, à quoi, et de quoi les suivre. */
export function SubagentBar({ tasks, onOpen }: { tasks: SubTask[]; onOpen: (id: string | null) => void }) {
  const live = tasks.filter((t) => t.status === "running");
  const now = useNow(live.length > 0);
  const last = live[0];
  if (!last) return null;
  const oldest = Math.min(...live.map((t) => t.startedAt));
  return (
    <section className="sub-bar" aria-label={tr("Sous-agents")}>
      <span className="spinner" aria-hidden="true" />
      <span className="sub-bar-text">
        <span role="status">{live.length > 1 ? tr("{0} sous-agents au travail", live.length) : tr("Un sous-agent au travail")}</span>
        <span className="muted">{live.length === 1 && last.lastTool ? `${last.lastTool}, ` : ""}{fmtDuration((now - oldest) / 1000)}</span>
      </span>
      <button type="button" className="btn ghost" onClick={() => onOpen(live.length === 1 ? last.id : null)}>
        {tr("Suivre")}
      </button>
    </section>
  );
}

/** Le volet : les sous-agents de la conversation, puis ce que fait celui que l'on ouvre. */
export function SubagentsPanel({ tasks, open, onOpen, onClose }: { tasks: SubTask[]; open: string | null; onOpen: (id: string | null) => void; onClose: () => void }) {
  const shown = open ? tasks.find((t) => t.id === open) : undefined;
  const now = useNow(tasks.some((t) => t.status === "running"));
  return (
    <aside className="ws-panel sub-panel" aria-label={tr("Sous-agents")}>
      <div className="ws-head">
        {shown && (
          <button type="button" className="icon-btn" aria-label={tr("Tous les sous-agents")} title={tr("Tous les sous-agents")} onClick={() => onOpen(null)}>
            <Icon name="chevronLeft" size={16} />
          </button>
        )}
        <div className="ws-title">
          <Icon name="layers" size={16} /> <span>{shown ? tr("Sous-agent") : tr("Sous-agents")}</span>
        </div>
        <button type="button" className="icon-btn" aria-label={tr("Fermer")} title={tr("Fermer")} onClick={onClose}>
          <Icon name="close" size={16} />
        </button>
      </div>
      {shown ? (
        <Follow key={shown.id} task={shown} now={now} />
      ) : (
        <div className="sub-body">
          {tasks.length === 0 && <p className="muted small">{tr("L'agent n'a lancé aucun sous-agent dans cette conversation.")}</p>}
          <ul className="sub-list">
            {tasks.map((t) => (
              <li key={t.id}>
                <button type="button" onClick={() => onOpen(t.id)}>
                  <Mark status={t.status} />
                  <span className="sub-goal">{t.goal}</span>
                  <span className="sub-meta">
                    {t.status === "running" && t.lastTool ? t.lastTool : WORDS[t.status]}, {tools(t)}, {fmtDuration(seconds(t, now))}
                  </span>
                </button>
              </li>
            ))}
          </ul>
        </div>
      )}
    </aside>
  );
}

/** Entre deux lectures d'un sous-agent au travail, si aucun événement n'arrive (un texte long, une commande lente). */
const POLL_MS = 4000;

function Follow({ task, now }: { task: SubTask; now: number }) {
  const conv = useConv();
  const [steps, setSteps] = useState<SubStep[] | null>(null);
  const [err, setErr] = useState("");
  const [stopping, setStopping] = useState(false);
  const read = useRef<{ steps: SubStep[]; epoch: string }>({ steps: [], epoch: "" });
  const busy = useRef(false);
  const again = useRef(false);
  const alive = useRef(true);
  const body = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const running = task.status === "running";

  /** Lit la suite ; une demande arrivée pendant une lecture en refait une après. */
  const load = useCallback(async () => {
    if (busy.current) {
      again.current = true;
      return;
    }
    busy.current = true;
    try {
      let more = true;
      while (more && alive.current) {
        again.current = false;
        const from = nextFrom(read.current.steps);
        const page = await conv.call<StepsPage>("subagent.steps", { subagent_id: task.id, from, epoch: read.current.epoch });
        if (!alive.current) return;
        if (!page.found) {
          setErr(tr("Ce sous-agent n'est plus connu du serveur."));
          return;
        }
        read.current = { steps: addPage(read.current.steps, page), epoch: page.epoch };
        setErr("");
        setSteps(read.current.steps);
        const fresh = readTask(page.task);
        if (fresh) conv.sawSubagent(fresh);
        more = again.current || (page.steps.length > 0 && read.current.steps.length < page.total);
      }
    } catch (e) {
      if (alive.current) setErr(errorText(e));
    } finally {
      busy.current = false;
    }
  }, [conv, task.id]);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  // Chaque outil lancé et la fin font relire ; entre les deux, une lecture de temps en temps.
  useEffect(() => void load(), [load, task.toolCount, task.status]);
  useEffect(() => {
    if (!running) return;
    const t = setInterval(() => void load(), POLL_MS);
    return () => clearInterval(t);
  }, [running, load]);

  // Le bas reste visible tant que la personne n'a pas remonté.
  useEffect(() => {
    const el = body.current;
    if (el && stick.current && running) el.scrollTop = el.scrollHeight;
  }, [steps, running]);

  const items = useMemo(() => stepItems(steps ?? []), [steps]);
  const stop = () => {
    setStopping(true);
    conv.call("subagent.interrupt", { subagent_id: task.id }).catch((e) => {
      setStopping(false);
      setErr(errorText(e));
    });
  };
  // Son dernier texte est son compte rendu : il n'est pas montré deux fois.
  const lastText = [...(steps ?? [])].reverse().find((s) => s.kind === "text");
  const report = !running && task.summary && !(lastText?.kind === "text" && lastText.text.trim() === task.summary.trim()) ? task.summary : "";

  return (
    <>
      <div className="sub-about">
        <details className="sub-goal-full">
          <summary>{task.goal}</summary>
        </details>
        <div className="sub-line">
          <Mark status={task.status} />
          <span className="sub-meta" role="status">
            {WORDS[task.status]}, {tools(task)}, {fmtDuration(seconds(task, now))}
          </span>
          {running && (
            <button type="button" className="btn ghost" disabled={stopping} onClick={stop}>
              {tr("Arrêter")}
            </button>
          )}
        </div>
      </div>
      <div
        className="sub-body"
        ref={body}
        onScroll={(e) => {
          const el = e.currentTarget;
          stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
        }}
      >
        {steps === null && !err && <p className="muted small">{tr("Chargement…")}</p>}
        {steps?.length === 0 && !report && <p className="muted small">{running ? tr("Il n'a encore lancé aucun outil.") : tr("Le détail de son travail n'est plus gardé.")}</p>}
        {items.map((it) =>
          it.kind === "tool" ? (
            <ToolView key={it.id} tool={it} />
          ) : it.kind === "user" ? (
            <p key={it.id} className="sub-told"><span className="muted small">{tr("Consigne reçue en route")}</span>{it.text}</p>
          ) : it.kind === "assistant" ? (
            <Markdown key={it.id} text={it.text} />
          ) : null,
        )}
        {report && (
          <div className="sub-report">
            <h3>{tr("Son compte rendu")}</h3>
            <Markdown text={report} />
          </div>
        )}
        {err && <p className="error small">{err}</p>}
      </div>
    </>
  );
}
