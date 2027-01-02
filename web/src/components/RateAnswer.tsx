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
      {value?.good === false && (
        <span className="rate-reasons" role="group" aria-label={tr("Pourquoi ?")}>
          {REASONS.map((r) => (
            <button key={r} type="button" className={`msg-act${value.reason === r ? " on" : ""}`} aria-pressed={value.reason === r} onClick={() => onRate({ good: false, reason: value.reason === r ? null : r, comment: value.comment })}>
              {tr(LABELS[r])}
            </button>
          ))}
          <input
            key={value.comment ?? ""}
            className="input rate-comment"
            defaultValue={value.comment ?? ""}
            maxLength={1000}
            placeholder={tr("Un commentaire (facultatif)")}
            aria-label={tr("Un commentaire (facultatif)")}
            onBlur={(e) => {
              const comment = e.target.value.trim();
              if (comment !== (value.comment ?? "")) onRate({ good: false, reason: value.reason, comment: comment || null });
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.nativeEvent.isComposing) e.currentTarget.blur();
            }}
          />
          {onTestCase && (
            <button type="button" className="msg-act" onClick={onTestCase}>
              {tr("Préparer un cas de test")}
            </button>
          )}
        </span>
      )}
    </>
  );
}
