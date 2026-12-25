"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { registerSaver } from "@/lib/studioSettle";
import { useUnsaved } from "@/lib/useUnsaved";
import { HttpError } from "@/lib/api";
import { errorText } from "@/lib/rpc";
import { getArtifact, type Artifact } from "@/lib/artifacts";
import { saveStudio } from "@/lib/studio";

export type SaveStatus = "saved" | "dirty" | "saving" | "conflict" | "error";

/** Délai avant d'enregistrer après la dernière modification. */
export const SAVE_DELAY_MS = 1500;
/** Délai avant de réessayer seul après un échec (réseau coupé, serveur en redémarrage). */
export const RETRY_DELAY_MS = 8000;

/**
 * L'enregistrement automatique d'un éditeur du Studio : un seul envoi à la fois, la version de base suivie à
 * chaque réponse, un conflit (HTTP 409) arrête tout jusqu'à ce que la personne choisisse. L'enregistrement en
 * attente part aussi quand l'éditeur se ferme ou que la page passe en arrière-plan. Un envoi qui échoue garde son
 * contenu et repart seul.
 */
export function useStudioSave(art: Pick<Artifact, "id" | "version">, onSaved: (a: Artifact, content: string) => void) {
  const [status, setStatus] = useState<SaveStatus>("saved");
  const [error, setError] = useState("");
  const base = useRef(art.version);
  const pending = useRef<{ content: string; preview?: () => Promise<string | null> } | null>(null);
  const mine = useRef<string | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const running = useRef<Promise<void> | null>(null);
  const live = useRef(true);
  const again = useRef<() => Promise<void>>(async () => undefined);
  const saved = useRef(onSaved);
  saved.current = onSaved;
  const id = art.id;

  const send = useCallback(async () => {
    let job = pending.current;
    try {
      while (pending.current) {
        job = pending.current;
        pending.current = null;
        if (live.current) setStatus("saving");
        const preview = job.preview ? await job.preview().catch(() => null) : null;
        const r = await saveStudio(id, job.content, { baseVersion: base.current, preview });
        if ("conflict" in r) {
          mine.current = pending.current ? (pending.current as { content: string }).content : job.content;
          pending.current = null;
          if (live.current) {
            setError(r.conflict);
            setStatus("conflict");
          }
          return;
        }
        base.current = r.artifact.version;
        saved.current(r.artifact, job.content);
        if (live.current) setError("");
      }
      if (live.current) setStatus("saved");
    } catch (e) {
      // Rien n'est perdu : ce qui n'est pas parti attend, sauf si une frappe plus récente l'a déjà remplacé.
      pending.current ??= job;
      if (timer.current) clearTimeout(timer.current);
      if (live.current) {
        setError(errorText(e));
        setStatus("error");
        // Un refus (trop gros, plus de droits) ne changera pas tout seul : seul un serveur injoignable ou en panne se retente.
        if (!(e instanceof HttpError) || e.status >= 500) timer.current = setTimeout(() => void again.current(), RETRY_DELAY_MS);
      }
    }
  }, [id]);
  /** Un seul envoi à la fois ; la promesse se résout quand plus rien n'est en route. */
  const run = useCallback((): Promise<void> => {
    running.current ??= send().finally(() => {
      running.current = null;
    });
    return running.current;
  }, [send]);
  again.current = run;

  const queue = useCallback(
    (content: string, preview?: () => Promise<string | null>) => {
      if (mine.current !== null) {
        mine.current = content;
        return;
      }
      pending.current = { content, preview };
      setStatus("dirty");
      if (timer.current) clearTimeout(timer.current);
      timer.current = setTimeout(() => void run(), SAVE_DELAY_MS);
    },
    [run],
  );

  const flush = useCallback(async () => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
    if (pending.current || running.current) await run();
  }, [run]);
  // Un échec ou un conflit laisse un texte que le serveur n'a pas : partir se demande.
  useUnsaved(status === "error" || status === "conflict");

  /** Garder ma version : repart de la version courante du serveur et la remplace par la mienne. */
  const keepMine = useCallback(async () => {
    const content = mine.current;
    if (content === null) return;
    try {
      const cur = await getArtifact(id);
      base.current = cur.artifact.version;
      mine.current = null;
      pending.current = { content };
      setError("");
      await run();
    } catch (e) {
      setError(errorText(e));
      setStatus("error");
    }
  }, [id, run]);

  useEffect(() => {
    live.current = true;
    const hide = () => void (document.visibilityState === "hidden" && flush());
    const online = () => void flush();
    const off = registerSaver(flush);
    window.addEventListener("online", online);
    document.addEventListener("visibilitychange", hide);
    const bye = () => void flush();
    window.addEventListener("pagehide", bye);
    return () => {
      live.current = false;
      off();
      window.removeEventListener("online", online);
      document.removeEventListener("visibilitychange", hide);
      window.removeEventListener("pagehide", bye);
      void flush();
    };
  }, [flush]);

  return { status, error, queue, flush, keepMine };
}
