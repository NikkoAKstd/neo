import { tr } from "@/lib/i18n";
// Titre d'onglet et notifications du navigateur : savoir qu'un tour est fini ou qu'une demande attend, sans
// garder l'onglet sous les yeux. Pures, testées dans notify.test.ts.

export const NOTIFY_KEY = "neo.notify";
export const NOTIFY_EVENT = "neo:notify";

export type Attention = { title: string; running: boolean; approval: boolean; question: boolean };

/** Le titre de l'onglet : l'état d'abord quand il demande une action, puis la conversation. */
export function tabTitle(a: Attention): string {
  const name = a.title.trim() || "Neo";
  const suffix = name === "Neo" ? "" : tr(" · Neo");
  if (a.approval) return tr("● Approbation requise · {0}", name);
  if (a.question) return tr("● Question de l'assistant · {0}", name);
  if (a.running) return `… ${name}${suffix}`;
  return `${name}${suffix}`;
}

export type Note = { title: string; body: string; tag: string };

const clip = (s: string, n: number) => (s.length > n ? `${s.slice(0, n - 1).trimEnd()}…` : s);

export function approvalNote(command: string, conversation: string): Note {
  return { title: tr("Approbation requise"), body: clip([conversation.trim(), command.trim()].filter(Boolean).join(" : "), 140), tag: "neo-approval" };
}

export function questionNote(conversation: string): Note {
  return { title: tr("L'assistant attend votre réponse"), body: clip(conversation.trim() || tr("Une question est posée."), 140), tag: "neo-question" };
}

/** Un tour de moins de 10 s ne vaut pas une notification : on était sans doute encore devant l'écran. */
export const MIN_TURN_SECONDS = 10;

export function doneNote(conversation: string, seconds: number, failed: boolean): Note | null {
  if (seconds < MIN_TURN_SECONDS) return null;
  return {
    title: failed ? tr("Le tour s'est terminé sur une erreur") : tr("Tour terminé"),
    body: clip(conversation.trim() || "Neo", 140),
    tag: "neo-done",
  };
}
