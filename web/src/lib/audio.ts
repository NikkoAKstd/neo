import { tr } from "@/lib/i18n";
// Voix : POST /api/audio/speak (crates/server/src/rest/audio.rs). Le serveur appelle le modèle que
// `routing.speech` déclare ; sans lui il répond 400 et le texte de l'erreur dit quoi régler.

import { audioUrl } from "./voiceAgent";
import { apiJson } from "./api";

/** Lit `text` à voix haute ; rend un arrêt, ou lève l'erreur du serveur (par exemple « aucun modèle »). */
export async function speak(text: string): Promise<{ stop: () => void; done: Promise<void> }> {
  const r = await apiJson<{ ok: boolean; data_url: string }>(audioUrl("speak"), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ text: text.slice(0, 4000) }),
  });
  const audio = new Audio(r.data_url);
  const done = new Promise<void>((resolve, reject) => {
    audio.onended = () => resolve();
    audio.onerror = () => reject(new Error(tr("lecture impossible")));
  });
  await audio.play();
  return { stop: () => audio.pause(), done };
}
