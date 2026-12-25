"use client";

import { useEffect, useRef, useState } from "react";
import { codePulls, codeReview, forgeName, forgeOf, lastChoice, pullAsked, pullWord, repoPath, saveReview, sendReview, type CodeInfo, type EditedReview, type ReviewDraft } from "@/lib/code";
import { tr, trn } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { useConv } from "@/lib/useConversation";
import { CodeDialog } from "./CodeDialogs";
import { RepoSearch, Search } from "./CodeStart";
import { Icon } from "./Icon";
import { DiffBlock } from "./TurnSummary";

/** Relire la PR d'une autre personne : le bouton de l'accueil du mode Code, et le choix de la PR. */
export function ReviewStart({ onError }: { onError: (m: string) => void }) {
  const conv = useConv();
  const [open, setOpen] = useState(false);
  const [repo, setRepo] = useState("");
  const close = () => (setOpen(false), setRepo(""));
  const start = (pull: string, of?: string) => {
    close();
    onError("");
    const before = lastChoice();
    conv.setDraft({ code: { pull, repo: of, environment: before.environment } });
    conv.send(tr("Relis cette {0}.", of ? pullWord(of) : pull.includes("!") || pull.includes("/-/") ? "MR" : "PR")).catch((e: unknown) => {
      conv.setDraft({ code: before });
      onError(errorText(e));
    });
  };
  return (
    <>
      <button type="button" className="code-issues" data-tour="review-pr" onClick={() => setOpen(true)}>
        <Icon name="search" size={16} />
        <span className="code-row-main"><strong>{tr("Relire une PR")}</strong></span>
      </button>
      {open && (
        <CodeDialog
          wide
          title={repo ? tr("Quelle {0} de {1} ?", pullWord(repo), repoPath(repo)) : tr("Relire une PR")}
          about={tr("Neo lit la PR (ou la MR) d'une autre personne et prépare des commentaires, ligne par ligne. Rien n'est publié : vous les corrigez, puis vous les envoyez.")}
          onClose={close}
        >
          <div className="review-pick">
            {repo ? (
              <Search
                key={repo}
                placeholder={tr("Numéro, titre ou auteur")}
                empty={tr("Aucune {0} ouverte ne correspond.", pullWord(repo))}
                load={(q) =>
                  codePulls(repo).then((l) =>
                    l
                      .filter((p) => `${p.number} ${p.title} ${p.author}`.toLowerCase().includes(q.replace(/^[#!]/, "").toLowerCase()))
                      .map((p) => ({ id: String(p.number), label: p.title, hint: `${forgeOf(repo) === "gitlab" ? "!" : "#"}${p.number} · ${p.author}`, badge: p.draft ? tr("brouillon") : undefined })),
                  )
                }
                onPick={(r) => start(r.id, repo)}
              />
            ) : (
              <RepoSearch
                placeholder={tr("Adresse de la PR, ou dépôt")}
                before={(q) => {
                  const name = pullAsked(q);
                  return name ? [{ id: q.trim(), label: name, hint: tr("Relire cette {0}", name.includes("!") ? "MR" : "PR"), icon: "branch" as const }] : null;
                }}
                onPick={(id) => (pullAsked(id) ? start(id) : setRepo(id))}
              />
            )}
          </div>
          <div className="card-actions">
            {repo && <button type="button" className="btn" onClick={() => setRepo("")}>{tr("Autre dépôt")}</button>}
            <button type="button" className="btn" onClick={close}>{tr("Annuler")}</button>
          </div>
        </CodeDialog>
      )}
    </>
  );
}

const edited = (r: ReviewDraft, removed: number[]): EditedReview => ({ summary: r.summary, comments: r.comments.map((c) => ({ id: c.id, body: c.body })), removed });

/** Le brouillon de la relecture : la personne corrige, retire, puis envoie exactement ce qu'elle voit. */
export function ReviewDialog({ id, info, onClose, onSent }: { id: string; info: CodeInfo; onClose: () => void; onSent: (n: number) => void }) {
  const [r, setR] = useState<ReviewDraft | null>(null);
  const [removed, setRemoved] = useState<number[]>([]);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const dirty = useRef(false);
  useEffect(() => {
    codeReview(id).then(setR, (e) => setErr(errorText(e)));
  }, [id]);
  const change = (next: ReviewDraft) => {
    dirty.current = true;
    setR(next);
  };
  const run = (work: () => Promise<void>) => {
    setBusy(true);
    setErr("");
    work().catch((e) => (setBusy(false), setErr(errorText(e))));
  };
  // Fermer garde les corrections ; ce qui n'a pas changé n'est pas réécrit.
  const close = () => {
    if (busy) return;
    if (!r || !dirty.current) return onClose();
    run(() => saveReview(id, edited(r, removed)).then(onClose));
  };
  const send = () =>
    run(async () => {
      try {
        onSent(await sendReview(id, edited(r!, removed)));
      } catch (e) {
        // Une partie a pu partir : ce qui reste est relu avant de réessayer.
        await codeReview(id).then((left) => (setR(left), setRemoved([])), () => undefined);
        throw e;
      }
    });
  const word = pullWord(info.repo);
  const n = r?.comments.length ?? 0;
  const ready = !!r && (n > 0 || r.summary.trim() !== "") && r.comments.every((c) => c.body.trim() !== "");
  return (
    <CodeDialog
      wide
      title={tr("Relecture de la {0} {1}", word, `${word === "MR" ? "!" : "#"}${info.review?.number ?? ""}`)}
      about={tr("Vos commentaires partent sous votre compte {0}, sans approuver ni bloquer la {1}.", forgeName(info.repo), word)}
      onClose={close}
    >
      {!r && !err && <p className="muted"><span className="spinner" aria-hidden="true" />{" "}{tr("Chargement…")}</p>}
      {r && n === 0 && <p className="muted">{tr("Aucun commentaire à envoyer.")}</p>}
      {r?.comments.map((c) => (
        <section key={c.id} className="review-note" aria-label={c.place}>
          <header>
            <code>{c.place}</code>
            <button
              type="button"
              className="icon-btn"
              aria-label={tr("Retirer le commentaire sur {0}", c.place)}
              title={tr("Retirer")}
              disabled={busy}
              onClick={() => (setRemoved([...removed, c.id]), change({ ...r, comments: r.comments.filter((x) => x.id !== c.id) }))}
            >
              <Icon name="trash" size={15} />
            </button>
          </header>
          <DiffBlock text={c.excerpt.join("\n")} />
          <textarea
            className="input"
            rows={Math.min(8, Math.max(2, Math.ceil(c.body.length / 60)))}
            aria-label={tr("Commentaire sur {0}", c.place)}
            value={c.body}
            disabled={busy}
            onChange={(e) => change({ ...r, comments: r.comments.map((x) => (x.id === c.id ? { ...x, body: e.target.value } : x)) })}
          />
        </section>
      ))}
      {r && (
        <label>
          {tr("Message général (facultatif)")}
          <textarea className="input" rows={2} value={r.summary} disabled={busy} onChange={(e) => change({ ...r, summary: e.target.value })} />
        </label>
      )}
      <div className="card-actions">
        {err && <p className="dlg-error" role="alert">{err}</p>}
        <button type="button" className="btn" data-first disabled={busy} onClick={close}>{tr("Fermer")}</button>
        <button type="button" className="btn primary" disabled={busy || !ready} onClick={send}>
          {busy && <span className="spinner" aria-hidden="true" />} {n > 0 ? trn(n, "Envoyer {0} commentaire", "Envoyer {0} commentaires") : tr("Envoyer")}
        </button>
      </div>
    </CodeDialog>
  );
}
