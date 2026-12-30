"use client";

import { tr } from "@/lib/i18n";
import { useEffect, useRef, useState } from "react";
import { SETTLE_MS, describeApproval, fileAction, fileActionLabel, fileChange, keyChoice, remaining, riskOf, waitLabel } from "@/lib/approval";
import type { ApprovalCard, ClarifyCard } from "@/lib/conversation";
import { PLAN_APPROVE, PLAN_MODE_QID } from "@/lib/conversation";
import { useConv, useConvState } from "@/lib/useConversation";
import { Icon } from "./Icon";
import { Info } from "./Info";
import { Markdown } from "./Markdown";

const LABEL: Record<string, string> = {
  once: tr("Une fois"),
  session: tr("Pour la session"),
  always: tr("Toujours"),
  deny: tr("Refuser"),
};
const KEY: Record<string, string> = { once: "O", session: "S", always: "A", deny: "N" };

function isTyping(t: EventTarget | null): boolean {
  const el = t as HTMLElement | null;
  return !!el && (el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.tagName === "SELECT" || el.isContentEditable);
}

/**
 * Carte d'approbation : la commande entière, où elle s'exécute, ce qu'elle risque (indication de lecture : le
 * serveur reste juge), le délai avant refus automatique, et les touches O / S / A / N (Alt + lettre depuis le champ
 * de saisie) tant que la carte est la première en attente.
 */
export function ApprovalView({ card, active = true }: { card: ApprovalCard; active?: boolean }) {
  const conv = useConv();
  const st = useConvState();
  const choices = card.choices.filter((c) => c !== "deny");
  const risk = riskOf(card.command);
  const shownAt = useRef(Date.now());
  // Une demande rejointe en route a déjà attendu : son délai court depuis sa première apparition.
  const born = useRef(Date.now() - (card.openForS ?? 0) * 1000);
  const [left, setLeft] = useState<number | null>(() => remaining(card.timeoutS, (card.openForS ?? 0) * 1000));
  const file = fileAction(card.command);
  const change = file ? fileChange(file, st.items.filter((i) => i.kind === "tool" && i.status === "running") as Array<{ name: string; args?: unknown }>) : null;
  const answer = (choice: string) => {
    if (Date.now() - shownAt.current < SETTLE_MS) return;
    void conv.approve(card, choice);
  };

  // Un léger retour tactile à l'arrivée d'une demande (téléphone seulement, quand le navigateur le permet).
  useEffect(() => {
    if (active && window.matchMedia?.("(pointer: coarse)").matches) navigator.vibrate?.(15);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (!card.timeoutS) return;
    const t = setInterval(() => setLeft(remaining(card.timeoutS, Date.now() - born.current)), 1000);
    return () => clearInterval(t);
  }, [card.timeoutS]);

  useEffect(() => {
    if (!active) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.metaKey || e.ctrlKey) return;
      // Dans un champ de saisie, seule Alt + lettre répond (jamais une lettre seule : on y écrit).
      const typing = isTyping(e.target);
      if (typing && !e.altKey) return;
      const key = e.altKey && e.code.startsWith("Key") ? e.code.slice(3) : e.key;
      const c = keyChoice(key, card.choices);
      if (!c) return;
      e.preventDefault();
      // Touche restée enfoncée depuis la carte précédente : elle ne vaut pas pour celle-ci.
      if (!e.repeat) answer(c);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active, card, conv]);

  return (
    <div className={`card approval risk-${risk.level}`} role="alertdialog" aria-label={tr("Approbation requise")}>
      <div className="card-title">
        <Icon name="shield" size={16} />
        <span>{tr("Approbation requise")}</span>
        {risk.label && <span className={`risk risk-${risk.level}`}>{risk.label}</span>}
        {left != null && (
          <span className={`approval-left${left <= 10 ? " soon" : ""}`} title={tr("Sans réponse, la demande est refusée")}>
            {tr("refus automatique dans {0}", waitLabel(left))}
          </span>
        )}
      </div>
      {file ? (
        <>
          <p className="card-desc">
            {fileActionLabel(file)} <code>{file.path}</code>
          </p>
          {change ? (
            <pre className="cmd multiline change" tabIndex={0} aria-label={tr("Ce qui sera écrit")}>
              {change.map((l, i) => (
                <span key={i} className={l.sign === "+" ? "add" : l.sign === "-" ? "del" : undefined}>
                  {`${l.sign} ${l.text}\n`}
                </span>
              ))}
            </pre>
          ) : (
            card.description && <p className="card-desc pre">{describeApproval(card.description)}</p>
          )}
        </>
      ) : (
        <>
      {card.description && <p className="card-desc">{describeApproval(card.description)}</p>}
      <pre className={`cmd${card.command.includes("\n") ? " multiline" : ""}`} tabIndex={0} aria-label={tr("Commande à approuver")}>
        {!card.command.includes("\n") && <span className="cmd-prompt" aria-hidden="true">$ </span>}
        {card.command}
      </pre>
        </>
      )}
      <div className="approval-meta muted small">
        {st.workspaceName && st.workspaceName !== "default" && (
          <span>
            <Icon name="folder" size={13} /> {st.workspaceName}
          </span>
        )}
        {risk.why && <span>{tr("Cette commande")}{" "}{risk.why}.</span>}
      </div>
      {card.timeoutS ? (
        <div className="approval-timer" aria-hidden="true">
          <span style={{ animationDuration: `${card.timeoutS}s` }} />
        </div>
      ) : null}
      <div className="card-actions">
        {choices.map((c, i) => (
          <button key={c} type="button" className={`btn${i === 0 ? " primary" : ""}`} onClick={() => answer(c)}>
            {LABEL[c] ?? c}
            {active && KEY[c] && <kbd title={tr("{0}, ou Alt + {1} depuis le champ de saisie", KEY[c], KEY[c])}>{KEY[c]}</kbd>}
          </button>
        ))}
        <button type="button" className="btn danger" onClick={() => answer("deny")}>
          {tr("Refuser")}
          {active && <kbd title={tr("N, ou Alt + N depuis le champ de saisie")}>N</kbd>}
        </button>
      </div>
      {choices.length > 1 && (
        <p className="muted small approval-scope">
          {file
            ? tr("Vaut pour ce fichier seulement")
            : /^computer: /.test(card.command)
              ? computerScope(card)
              : /^browser: /.test(card.command)
                ? tr("« Pour la session » : tout ce qu'il fera sur ce site")
                : /^web_fetch /.test(card.command)
                ? tr("« Pour la session » : toutes les pages de ce site")
                : tr("Vaut pour cette commande exacte seulement")}
          {choices.includes("always") ? tr(" ; « Toujours », jusqu'au redémarrage du serveur.") : "."}
        </p>
      )}
      {card.rule && (
        <div className="approval-rule">
          <span className="muted small">{tr("Vous l'avez déjà accepté {0} fois.", card.rule.times)}</span>
          <button type="button" className="btn" onClick={() => answer("rule")}>
            {tr("Accepter et ne plus demander pour")} <code>{card.rule.command}</code>
          </button>
          <Info about={tr("Ne plus demander")}>{tr("Neo ne demandera plus pour cette commande, dans vos conversations avec cet agent et dans ce dossier. « … » couvre d'autres noms (un test, un fichier), jamais une option de plus. Une commande dangereuse demande toujours, et une tâche planifiée aussi. Pour revenir en arrière : Réglages › Agents.")}</Info>
        </div>
      )}
    </div>
  );
}

/** Ce que couvre « Pour la session » sur un écran : le bureau isolé entier, ou un programme de l'ordinateur prêté. */
function computerScope(card: ApprovalCard): string {
  if (/^see /.test(card.description)) return tr("« Pour la session » : il voit l'écran tant que vous le partagez");
  if (/ on your own computer /.test(card.description)) return tr("« Pour la session » : tout ce qu'il fera dans ce programme");
  return tr("« Pour la session » : tout ce qu'il fera sur cet écran");
}

/** Le plan soumis en mode plan : rendu Markdown, puis approuver (l'agent agit) ou garder la main avec un commentaire. */
function PlanModeView({ card }: { card: ClarifyCard }) {
  const conv = useConv();
  const [comment, setComment] = useState("");
  const send = (answer: string) => void conv.answer(card, { [PLAN_MODE_QID]: answer });
  return (
    <div className="card clarify plan-mode" role="dialog" aria-label={tr("Plan à approuver")}>
      <div className="card-title">{tr("Plan à approuver")}</div>
      <div className="plan-mode-body">
        <Markdown text={card.plan ?? ""} />
      </div>
      <input
        className="input"
        placeholder={tr("Un commentaire pour réviser le plan (facultatif)")}
        value={comment}
        onChange={(e) => setComment(e.target.value)}
      />
      <div className="card-actions">
        <button type="button" className="btn primary" onClick={() => send(PLAN_APPROVE)}>
          {tr("Approuver et exécuter")}
        </button>
        <button type="button" className="btn" onClick={() => send(comment.trim() || tr("keep planning"))}>
          {comment.trim() ? tr("Envoyer le commentaire") : tr("Continuer à planifier")}
        </button>
      </div>
    </div>
  );
}

export function ClarifyView({ card }: { card: ClarifyCard }) {
  if (card.plan !== undefined) return <PlanModeView card={card} />;
  return <ClarifyForm card={card} />;
}

function ClarifyForm({ card }: { card: ClarifyCard }) {
  const conv = useConv();
  const [answers, setAnswers] = useState<Record<string, string>>({});
  const ready = card.questions.every((q) => (answers[q.qid] ?? "").trim() !== "");
  return (
    <div className="card clarify" role="dialog" aria-label={tr("Question de l'assistant")}>
      {card.questions.map((q) => (
        <div key={q.qid} className="clarify-q">
          <div className="card-title">{q.question}</div>
          {q.choices.length > 0 && (
            <div className="card-actions">
              {q.choices.map((c) => (
                <button
                  key={c}
                  type="button"
                  className={`btn${answers[q.qid] === c ? " active" : ""}`}
                  onClick={() => setAnswers({ ...answers, [q.qid]: c })}
                >
                  {c}
                </button>
              ))}
            </div>
          )}
          <input
            className="input"
            placeholder={q.choices.length ? tr("…ou une réponse libre") : tr("Votre réponse")}
            value={answers[q.qid] ?? ""}
            onChange={(e) => setAnswers({ ...answers, [q.qid]: e.target.value })}
          />
        </div>
      ))}
      <div className="card-actions">
        <button type="button" className="btn primary" disabled={!ready} onClick={() => void conv.answer(card, answers)}>
          {tr("Répondre")}
        </button>
      </div>
    </div>
  );
}
