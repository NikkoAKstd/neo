"use client";

import { useEffect, useState } from "react";
import { tr } from "@/lib/i18n";
import { serverInterface } from "@/lib/reasoning";
import { REASONS, type Rating, type Reason } from "@/lib/ratings";
import { Icon } from "./Icon";

const LABELS: Record<Reason, string> = { wrong: "Faux", incomplete: "Incomplet", too_long: "Trop long", not_asked: "Pas ce qui était demandé" };

/** « Bonne » ou « mauvaise » sous une réponse ; pour une mauvaise, une raison au choix. */
export function RateAnswer({ value, onRate, onTestCase }: { value?: Rating; onRate: (r: Rating | null) => void; onTestCase?: () => void }) {
  // `interface.ratings: false` hides them; nothing shows before the server has said.
  const [on, setOn] = useState(false);
  useEffect(() => {
    let live = true;
    void serverInterface().then((v) => live && setOn(v?.ratings !== false));
    return () => {
      live = false;
    };
  }, []);
  if (!on) return null;
  return (
    <>
      <button type="button" className={`msg-act${value?.good === true ? " on" : ""}`} aria-pressed={value?.good === true} aria-label={tr("Bonne réponse")} title={tr("Bonne réponse")} onClick={() => onRate(value?.good === true ? null : { good: true })}>
        <Icon name="thumbUp" size={14} />
      </button>
      <button type="button" className={`msg-act${value?.good === false ? " on" : ""}`} aria-pressed={value?.good === false} aria-label={tr("Mauvaise réponse")} title={tr("Mauvaise réponse")} onClick={() => onRate(value?.good === false ? null : { good: false })}>
        <Icon name="thumbDown" size={14} />
      </button>
      {value?.good === false && <Why value={value} onRate={onRate} onTestCase={onTestCase} />}
    </>
  );
}

/** Why the answer was bad: a reason to pick, a comment to send. Each thing that can be pressed looks like it. */
function Why({ value, onRate, onTestCase }: { value: Rating; onRate: (r: Rating) => void; onTestCase?: () => void }) {
  const saved = value.comment ?? "";
  const [draft, setDraft] = useState(saved);
  useEffect(() => setDraft(saved), [saved]);
  const changed = draft.trim() !== saved;
  const send = () => {
    if (changed) onRate({ good: false, reason: value.reason, comment: draft.trim() || null });
  };
  return (
    <form
      className="rate-why"
      aria-label={tr("Pourquoi ?")}
      onSubmit={(e) => {
        e.preventDefault();
        send();
      }}
    >
      <div className="rate-line">
        {REASONS.map((r) => (
          <button key={r} type="button" className="btn rate-reason" aria-pressed={value.reason === r} onClick={() => onRate({ good: false, reason: value.reason === r ? null : r, comment: draft.trim() || null })}>
            {tr(LABELS[r])}
          </button>
        ))}
      </div>
      <div className="rate-line">
        <input className="input rate-comment" value={draft} maxLength={1000} placeholder={tr("Un commentaire (facultatif)")} aria-label={tr("Un commentaire (facultatif)")} onChange={(e) => setDraft(e.target.value)} onBlur={send} />
        <button type="submit" className="btn primary" disabled={!changed}>
          {tr("Envoyer")}
        </button>
      </div>
      <p className="muted small" role="status">
        {saved && !changed ? tr("Commentaire enregistré") : ""}
      </p>
      {onTestCase && (
        <div className="rate-line">
          <button type="button" className="btn" onClick={onTestCase}>
            {tr("Préparer un cas de test")}
          </button>
        </div>
      )}
    </form>
  );
}
