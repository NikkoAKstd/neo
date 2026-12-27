"use client";

import { useEffect, useRef, useState } from "react";
import { copyText } from "@/lib/clipboard";
import { COMPARE_MAX, COMPARE_MIN, nextPick, type Compare, type CompareAnswer } from "@/lib/compare";
import { providerErrorText } from "@/lib/conversation";
import { fmtDuration } from "@/lib/duration";
import { tr } from "@/lib/i18n";
import { formatCost, formatTokens } from "@/lib/models";
import { decimal } from "@/lib/numbers";
import { BarSelect } from "./ComposerControls";
import { Icon } from "./Icon";
import { Info } from "./Info";
import { Markdown } from "./Markdown";
import { UserBubble } from "./UserBubble";

/** Les modèles à comparer, au-dessus de la zone de saisie : le prochain message leur est posé à tous. */
export function CompareBar({ models, picks, onChange, onClose }: {
  models: { value: string; label: string }[];
  picks: string[];
  onChange: (picks: string[]) => void;
  onClose: () => void;
}) {
  const extra = picks.length < COMPARE_MAX ? nextPick(models, picks) : undefined;
  return (
    <div className="cmp-bar" role="group" aria-label={tr("Modèles à comparer")}>
      <div className="cmp-bar-head">
        <Icon name="columns" size={15} />
        <span>{tr("Comparer")}</span>
        <Info about={tr("Comparer")}>
          {tr("Votre prochain message est posé à chaque modèle, sans outil. Vous gardez une réponse et la conversation continue avec son modèle. Chaque réponse est facturée.")}
        </Info>
        <button type="button" className="icon-btn" aria-label={tr("Ne plus comparer")} title={tr("Ne plus comparer")} onClick={onClose}>
          <Icon name="close" size={15} />
        </button>
      </div>
      <div className="cmp-picks">
        {picks.map((p, i) => (
          <span key={i} className="cmp-pick">
            <BarSelect
              label={tr("Modèle {0}", i + 1)}
              title={tr("Modèle {0}", i + 1)}
              value={p}
              options={models.filter((m) => m.value === p || !picks.includes(m.value))}
              onChange={(v) => onChange(picks.map((x, k) => (k === i ? v : x)))}
            />
            {picks.length > COMPARE_MIN && (
              <button type="button" className="icon-btn" aria-label={tr("Retirer le modèle {0}", i + 1)} title={tr("Retirer")} onClick={() => onChange(picks.filter((_, k) => k !== i))}>
                <Icon name="close" size={14} />
              </button>
            )}
          </span>
        ))}
        {extra && (
          <button type="button" className="btn ghost" onClick={() => onChange([...picks, extra])}>
            <Icon name="plus" size={14} /> {tr("Un troisième")}
          </button>
        )}
      </div>
    </div>
  );
}

/** Les secondes depuis le départ, tant que le modèle écrit. */
function Elapsed() {
  const [secs, setSecs] = useState(0);
  useEffect(() => {
    const from = Date.now();
    const t = setInterval(() => setSecs(Math.round((Date.now() - from) / 1000)), 1000);
    return () => clearInterval(t);
  }, []);
  return <>{fmtDuration(secs)}</>;
}

/** « 4,2 s · 0,003 $ » ; sans prix connu, les jetons écrits. */
function facts(a: CompareAnswer): string {
  const time = a.seconds < 60 ? `${decimal(a.seconds, 1)} s` : fmtDuration(a.seconds);
  if (a.cost_usd != null) return `${time} · ${formatCost(a.cost_usd)}`;
  return a.output_tokens > 0 ? `${time} · ${tr("{0} jetons", formatTokens(a.output_tokens))}` : time;
}

/**
 * Les réponses côte à côte (en onglets sur téléphone). Rien n'est dans la conversation tant qu'aucune n'est gardée.
 */
export function ComparePanel({ compare, nameOf, onKeep, onClose }: {
  compare: Compare;
  nameOf: (model: string) => string;
  onKeep: (index: number) => Promise<void>;
  onClose: () => void;
}) {
  const [on, setOn] = useState(0);
  const [keeping, setKeeping] = useState(false);
  const [copied, setCopied] = useState(-1);
  const root = useRef<HTMLElement>(null);
  // On lit les réponses depuis leur début : la question arrive en haut de l'écran, puis rien ne bouge tout seul.
  useEffect(() => {
    root.current?.scrollIntoView({ block: "start" });
  }, [compare.compare_id]);
  const keep = async (i: number) => {
    setKeeping(true);
    await onKeep(i);
    setKeeping(false);
  };
  return (
    <section className="cmp" ref={root} aria-label={tr("Comparaison de modèles")}>
      <div className="msg user">
        <UserBubble text={compare.question} />
      </div>
      <div className="cmp-head">
        <div className="seg cmp-tabs" role="tablist" aria-label={tr("Réponses")}>
          {compare.answers.map((a, i) => (
            <button key={i} type="button" role="tab" aria-selected={on === i} className={on === i ? "on" : ""} onClick={() => setOn(i)}>
              {a.status === "running" && <span className="spinner" aria-hidden="true" />}
              <span className="cmp-tab">{nameOf(a.model)}</span>
            </button>
          ))}
        </div>
        <button type="button" className="btn ghost cmp-close" aria-label={tr("Fermer sans garder")} title={tr("Fermer sans garder")} onClick={onClose}>
          <Icon name="close" size={15} /> <span>{tr("Fermer sans garder")}</span>
        </button>
      </div>
      <div className="cmp-cols" style={{ ["--cmp-n" as string]: compare.answers.length }}>
        {compare.answers.map((a, i) => (
          <article key={i} className={`cmp-col${on === i ? " on" : ""}`} aria-label={nameOf(a.model)} aria-busy={a.status === "running"}>
            <header>
              <strong title={a.model}>{nameOf(a.model)}</strong>
              <span className="cmp-facts" title={a.status === "done" && a.output_tokens > 0 ? tr("{0} jetons lus, {1} écrits", formatTokens(a.input_tokens), formatTokens(a.output_tokens)) : undefined}>
                {a.status === "running" ? <Elapsed /> : a.status === "done" ? facts(a) : tr("Échec")}
              </span>
            </header>
            <div className="cmp-text">
              {a.text ? <Markdown text={a.text} /> : a.status === "running" && <span className="muted"><span className="spinner" aria-hidden="true" /> {tr("Réflexion…")}</span>}
              {a.error && <p className="cmp-error" role="status">{providerErrorText(a.error)}</p>}
              {a.cut && <p className="muted small">{tr("— réponse incomplète : le modèle a atteint sa limite de sortie.")}</p>}
            </div>
            {a.status === "done" && (
              <footer>
                <button type="button" className="btn primary" disabled={keeping} onClick={() => void keep(i)}>
                  {tr("Garder cette réponse")}<span className="sr-only"> {nameOf(a.model)}</span>
                </button>
                <button
                  type="button"
                  className="icon-btn"
                  aria-label={copied === i ? tr("Copié") : tr("Copier")}
                  title={copied === i ? tr("Copié") : tr("Copier")}
                  onClick={() =>
                    void copyText(a.text).then((ok) => {
                      if (!ok) return;
                      setCopied(i);
                      setTimeout(() => setCopied(-1), 1500);
                    })
                  }
                >
                  <Icon name={copied === i ? "check" : "copy"} size={15} />
                </button>
              </footer>
            )}
          </article>
        ))}
      </div>
    </section>
  );
}
