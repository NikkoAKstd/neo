"use client";

import { tr } from "@/lib/i18n";
import { useEffect, useRef, useState } from "react";
import { Icon } from "./Icon";
import { appendDictation, canRecord, startRecording, transcribe, voiceReady, type Recording } from "@/lib/voice";
import { errorText } from "@/lib/rpc";

/**
 * Bouton micro du composeur : un clic démarre l'enregistrement, un second l'arrête et insère le texte transcrit dans
 * le message (rien n'est envoyé). Caché sans micro, hors HTTPS/localhost, ou sans `routing.voice` côté serveur.
 */
export function DictateButton({ draft, setDraft, onError, disabled }: { draft: string; setDraft: (t: string) => void; onError: (m: string) => void; disabled?: boolean }) {
  const [ok, setOk] = useState(false);
  const [state, setState] = useState<"idle" | "rec" | "busy">("idle");
  const rec = useRef<Recording | null>(null);
  const latest = useRef(draft);
  latest.current = draft;
  useEffect(() => {
    let off = false;
    if (canRecord()) void voiceReady().then((v) => !off && setOk(v));
    return () => {
      off = true;
      rec.current?.cancel();
    };
  }, []);
  if (!ok) return null;
  const click = async () => {
    if (state === "busy") return;
    if (state === "rec") {
      setState("busy");
      try {
        const blob = await rec.current!.stop();
        rec.current = null;
        setDraft(appendDictation(latest.current, await transcribe(blob)));
      } catch (e) {
        onError(errorText(e));
      } finally {
        setState("idle");
      }
      return;
    }
    try {
      rec.current = await startRecording();
      setState("rec");
    } catch {
      onError(tr("Micro inaccessible : autorisez-le dans le navigateur."));
    }
  };
  const label = state === "rec" ? tr("Arrêter la dictée") : state === "busy" ? tr("Transcription…") : tr("Dicter le message");
  return (
    <button type="button" data-tour="dictate" className={`icon-btn dictate${state === "rec" ? " rec" : ""}`} aria-label={label} aria-pressed={state === "rec"} title={label} disabled={disabled || state === "busy"} onClick={() => void click()}>
      <Icon name="mic" size={17} />
    </button>
  );
}
