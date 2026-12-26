"use client";

import { useCallback, useEffect, useState, type FormEvent } from "react";
import { tr } from "@/lib/i18n";
import { answerOf, openInterview, pick, sendAnswers, type Draft, type InterviewPage as Page } from "@/lib/interviews";
import { day } from "@/lib/shares";

const MAX_CHARS = 3500;

/** La page d'une interview : les questions de l'agent, à quelqu'un sans compte. Aucune autre requête que celles du lien. */
export function InterviewPage() {
  const [state, setState] = useState<Page | "loading" | "gone" | "error" | "sent" | "taken">("loading");
  const [drafts, setDrafts] = useState<Draft[]>([]);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const load = useCallback(() => {
    setState("loading");
    openInterview(window.location.hash).then(
      (p) => {
        setState(!p ? "gone" : p.answered ? "taken" : p);
        if (p && !p.answered) setDrafts(p.questions.map(() => ({ picked: [], text: "" })));
      },
      () => setState("error"),
    );
  }, []);
  useEffect(() => {
    load();
    window.addEventListener("hashchange", load);
    return () => window.removeEventListener("hashchange", load);
  }, [load]);
  // Fermer l'onglet par mégarde ne doit pas perdre ce qui est écrit.
  const started = typeof state !== "string" && drafts.some((d) => answerOf(d) !== "");
  useEffect(() => {
    if (!started) return;
    const stay = (e: BeforeUnloadEvent) => e.preventDefault();
    window.addEventListener("beforeunload", stay);
    return () => window.removeEventListener("beforeunload", stay);
  }, [started]);

  if (typeof state === "string")
    return (
      <main className="shared shared-empty">
        {state === "loading" && <p role="status"><span className="spinner" aria-hidden="true" /> {tr("Chargement…")}</p>}
        {state === "sent" && <><h1>{tr("Merci, vos réponses sont envoyées")}</h1><p role="status">{tr("Vous pouvez fermer cette page.")}</p></>}
        {state === "taken" && <><h1>{tr("Ces questions ont déjà reçu une réponse")}</h1><p>{tr("Un lien ne sert qu'une fois. Pour ajouter quelque chose, demandez-en un autre.")}</p></>}
        {state === "gone" && <><h1>{tr("Ce lien n'est plus valable")}</h1><p>{tr("Il a expiré, ou il a été supprimé. Demandez-en un autre.")}</p></>}
        {state === "error" && <><h1>{tr("Le serveur ne répond pas")}</h1><button type="button" className="btn" onClick={load}>{tr("Réessayer")}</button></>}
      </main>
    );
  if (state.answered) return null;

  const change = (i: number, f: (d: Draft) => Draft) => setDrafts((all) => all.map((d, k) => (k === i ? f(d) : d)));
  const left = drafts.filter((d) => answerOf(d) === "").length;
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setErr("");
    try {
      const r = await sendAnswers(window.location.hash, drafts.map(answerOf));
      setState(r === "ok" ? "sent" : r);
    } catch {
      setErr(tr("L'envoi a échoué. Vos réponses sont toujours là : réessayez."));
    } finally {
      setBusy(false);
    }
  };
  return (
    <main className="shared interview">
      <header>
        <h1>{state.title}</h1>
        {state.who && <p>{tr("Pour {0}", state.who)}</p>}
        {state.intro && <p className="interview-intro">{state.intro}</p>}
      </header>
      <form onSubmit={(e) => void submit(e)}>
        {state.questions.map((q, i) => (
          <fieldset key={i}>
            <legend>{q.question}</legend>
            {q.choices.map((c) => (
              <label key={c} className="interview-choice">
                <input type={q.many ? "checkbox" : "radio"} name={`q${i}`} checked={drafts[i]?.picked.includes(c) ?? false} onChange={() => change(i, (d) => pick(d, c, q.many))} />
                <span>{c}</span>
              </label>
            ))}
            <textarea
              className="input"
              rows={q.choices.length ? 1 : 3}
              maxLength={MAX_CHARS}
              aria-label={q.choices.length ? tr("Autre chose à préciser : {0}", q.question) : q.question}
              placeholder={q.choices.length ? tr("Autre chose à préciser (facultatif)") : tr("Votre réponse")}
              value={drafts[i]?.text ?? ""}
              onChange={(e) => change(i, (d) => ({ ...d, text: e.target.value }))}
            />
          </fieldset>
        ))}
        {err && <p className="error" role="alert">{err}</p>}
        <div className="interview-send">
          <button className="btn primary" disabled={busy || left === drafts.length}>{busy ? tr("Envoi…") : tr("Envoyer mes réponses")}</button>
          <p className="muted small">{tr("Vos réponses seront lues par la personne qui vous a envoyé ce lien et par son assistant IA, Neo. Un seul envoi, jusqu'au {0}.", day(state.expires_at))}</p>
        </div>
      </form>
    </main>
  );
}
