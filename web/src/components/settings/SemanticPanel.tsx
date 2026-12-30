"use client";

import { useEffect, useState } from "react";
import { Info } from "../Info";
import { fmtBytes } from "@/lib/attach";
import { tr } from "@/lib/i18n";
import { formatTokens } from "@/lib/models";
import { errorText } from "@/lib/rpc";
import { ago } from "@/lib/sessions";
import { eraseSemantic, pauseSemantic, semanticStatus, type SemanticOutlook, type SemanticScope } from "@/lib/settings";
import { useDialogs } from "../Dialogs";
import { Err, useLoad } from "./common";

const POLL_MS = 5000;

/** Les documents gardés hors de l'index, tels que la configuration les nomme. */
function Scope({ scope }: { scope: SemanticScope }) {
  const lines = [
    scope.local_only && tr("Modèles d'une autre machine : refusés."),
    scope.exclude.length > 0 && tr("Fichiers et dossiers exclus : {0}", scope.exclude.join(", ")),
    scope.exclude_workspaces.length > 0 && tr("Espaces de travail exclus : {0}", scope.exclude_workspaces.join(", ")),
    scope.exclude_marked.length > 0 && tr("Documents exclus par une mention : {0}", scope.exclude_marked.join(", ")),
  ].filter((l): l is string => !!l);
  if (!scope.exclude.length && !scope.exclude_workspaces.length && !scope.exclude_marked.length) lines.push(tr("Aucun document exclu."));
  return <>{lines.map((l) => <p key={l} className="muted small">{l}</p>)}</>;
}

/** Ce qui se passera au prochain démarrage, avant que rien ne parte. */
function Next({ next }: { next: SemanticOutlook }) {
  return (
    <div className="banner" role="status">
      <div className="grow">
        <strong>{next.enabled ? tr("Au prochain redémarrage") : tr("Si vous l'allumez")}</strong>
        {next.host && !next.problem && (
          <p className="small">
            {next.local
              ? tr("Le modèle {0} est sur cette machine : aucun texte n'en sort.", next.model)
              : tr("Tout le texte des documents cherchés irait à {0} (modèle {1}).", next.host, next.model)}
          </p>
        )}
        {next.problem && <p className="small">{tr("Rien ne partirait : {0}", next.problem)}</p>}
        <Scope scope={next.scope} />
      </div>
    </div>
  );
}

/** L'index de la recherche par le sens : où va le texte, ce qui est fait, ce que ça coûte. */
export function SemanticPanel() {
  const r = useLoad(semanticStatus);
  const [busy, setBusy] = useState(false);
  const title = tr("Recherche par le sens");
  const { reload } = r;
  const d = r.data;
  const moving = !!d?.enabled && (d.working || d.waiting > 0);
  useEffect(() => {
    if (!moving) return;
    const t = setInterval(() => !document.hidden && reload(), POLL_MS);
    return () => clearInterval(t);
  }, [moving, reload]);
  const act = async (done: Promise<unknown>) => {
    setBusy(true);
    await done.then(reload, (e: unknown) => r.setErr(errorText(e)));
    setBusy(false);
  };
  const { confirm, dialogs } = useDialogs();
  const erase = async () => {
    const help = tr("Tout l'index est supprimé et mis en pause. Une fois repris, il se refait à partir des recherches suivantes, et le texte repart vers le modèle.");
    if (await confirm({ title: tr("Effacer l'index ?"), help, ok: tr("Effacer l'index"), danger: true })) await act(eraseSemantic());
  };
  return (
    <section className="panel form" aria-label={title}>
      <div className="card-title">
        {title} <Info about={title}>{tr("La recherche dans les documents trouve aussi ce qui veut dire la même chose que la question. L'index suit les dossiers où l'on cherche, avec les droits de la conversation, et oublie un document supprimé.")}</Info>
      </div>
      <Err text={r.err} />
      {dialogs}
      {d && !d.enabled && <p className="muted small">{tr("Éteinte : la recherche dans les documents se fait par les mots. Pour l'allumer : Réglages › Configuration, « semantic ».")}</p>}
      {d?.enabled && (
        <>
          {d.host && (
            <p className="small">
              {d.local
                ? tr("Le modèle {0} est sur cette machine : aucun texte n'en sort.", d.model)
                : tr("Tout le texte des documents cherchés est envoyé à {0} (modèle {1}). Les secrets connus sont masqués avant.", d.host, d.model)}
            </p>
          )}
          <div className="muted small">
            {[
              tr("{0} documents indexés, {1} passages, {2}", d.documents, d.passages, fmtBytes(d.bytes)),
              d.waiting > 0 && tr("{0} en attente", d.waiting),
              d.left_out > 0 && tr("{0} exclus", d.left_out),
              d.max_tokens_per_day > 0
                ? tr("{0} jetons aujourd'hui sur {1}", formatTokens(d.tokens_today), formatTokens(d.max_tokens_per_day))
                : tr("{0} jetons aujourd'hui", formatTokens(d.tokens_today)),
              !!d.looked_at && tr("vérifié {0}", ago(d.looked_at)),
            ].filter(Boolean).join(" · ")}
          </div>
          <Scope scope={d.scope} />
          {d.budget_reached && <div className="banner" role="status">{tr("Budget du jour atteint : l'index reprend demain. Les mots répondent pour le reste.")}</div>}
          {d.problem && <div className="banner" role="status">{tr("L'index est arrêté : {0}", d.problem)}</div>}
          <div className="row-actions">
            <button type="button" className="btn ghost" disabled={busy} onClick={() => void act(pauseSemantic(!d.paused))}>
              {d.paused ? tr("Reprendre l'index") : tr("Mettre l'index en pause")}
            </button>
            <button type="button" className="btn ghost" disabled={busy} onClick={() => void erase()}>{tr("Effacer l'index")}</button>
            {d.paused && <span className="muted small">{tr("En pause : les documents déjà indexés servent encore.")}</span>}
          </div>
        </>
      )}
      {d?.next && <Next next={d.next} />}
    </section>
  );
}
