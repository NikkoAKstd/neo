import { tr } from "@/lib/i18n";
// Dictée vocale : on enregistre au micro (MediaRecorder), le serveur transcrit (`POST /api/audio/transcribe`, modèle
// déclaré par `routing.voice`) et le texte rejoint le message. Aucune clé ne passe par le navigateur.

import { apiJson } from "./api";
import { audioUrl } from "./voiceAgent";

/** Le navigateur peut-il enregistrer ? (`getUserMedia` exige HTTPS ou localhost.) */
export function canRecord(): boolean {
  return typeof window !== "undefined" && window.isSecureContext && !!navigator.mediaDevices?.getUserMedia && typeof MediaRecorder !== "undefined";
}

export const voiceReady = async (): Promise<boolean> => {
  try {
    return (await apiJson<{ stt_ready?: boolean }>("/api/audio/voice-config")).stt_ready === true;
  } catch {
    return false;
  }
};

export type Recording = { stop: () => Promise<Blob>; cancel: () => void };

/** Démarre l'enregistrement ; `stop()` rend l'audio, `cancel()` le jette. Le micro est toujours relâché. */
export async function startRecording(): Promise<Recording> {
  const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
  const rec = new MediaRecorder(stream);
  const chunks: Blob[] = [];
  rec.ondataavailable = (e) => e.data.size > 0 && chunks.push(e.data);
  const release = () => stream.getTracks().forEach((t) => t.stop());
  rec.start();
  return {
    stop: () =>
      new Promise<Blob>((resolve) => {
        rec.onstop = () => {
          release();
          resolve(new Blob(chunks, { type: rec.mimeType || "audio/webm" }));
        };
        rec.stop();
      }),
    cancel: () => {
      rec.onstop = release;
      if (rec.state !== "inactive") rec.stop();
      else release();
    },
  };
}

function toDataUrl(b: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const r = new FileReader();
    r.onload = () => resolve(String(r.result));
    r.onerror = () => reject(new Error(tr("Lecture de l'enregistrement impossible.")));
    r.readAsDataURL(b);
  });
}

/** Le texte dit dans l'enregistrement (vide : rien n'a été entendu). */
export async function transcribe(b: Blob): Promise<string> {
  const data_url = await toDataUrl(b);
  const r = await apiJson<{ transcript?: string }>(audioUrl("transcribe"), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ data_url, mime_type: b.type }),
  });
  return (r.transcript ?? "").trim();
}

/** Ajoute `said` au brouillon : séparé par un espace, sans doubler les blancs. */
export function appendDictation(draft: string, said: string): string {
  const t = said.trim();
  if (!t) return draft;
  return draft && !/\s$/.test(draft) ? `${draft} ${t}` : `${draft}${t}`;
}
