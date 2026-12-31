import { tr } from "@/lib/i18n";
import { decimal } from "@/lib/numbers";
// Pièces jointes du composer : images (envoyées au serveur, lues par l'outil vision_analyze) et fichiers (déposés dans
// l'espace de travail de la session, référencés par @file:). Le message garde la trace sous forme de lignes finales
// lisibles, que la bulle sait remettre en pastilles. Pures, testées dans attach.test.ts.

export const IMAGE_MAX = 25 * 1024 * 1024;
export const FILE_MAX = 10 * 1024 * 1024;
export const ATTACH_MAX = 6;
export const IMAGE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];

export type Kind = "image" | "file";
export type Verdict = { ok: true; kind: Kind } | { ok: false; reason: string };

export function fmtBytes(n: number): string {
  if (n >= 1_048_576) return `${decimal(n / 1_048_576, n >= 10_485_760 ? 0 : 1)} ${tr("Mio")}`;
  if (n >= 1024) return `${Math.round(n / 1024)} ${tr("Kio")}`;
  return tr("{0} o", n);
}

/** Image (PNG, JPEG, GIF, WebP) ou fichier : jugé sur le type et la taille, avant tout envoi. */
export function classify(f: { name: string; type: string; size: number }): Verdict {
  if (f.size <= 0) return { ok: false, reason: tr("« {0} » est vide.", f.name) };
  if (IMAGE_TYPES.includes(f.type)) {
    return f.size > IMAGE_MAX ? { ok: false, reason: tr("« {0} » dépasse {1}.", f.name, fmtBytes(IMAGE_MAX)) } : { ok: true, kind: "image" };
  }
  if (f.type.startsWith("image/")) return { ok: false, reason: tr("« {0} » : seuls PNG, JPEG, GIF et WebP sont lus.", f.name) };
  return f.size > FILE_MAX ? { ok: false, reason: tr("« {0} » dépasse {1}.", f.name, fmtBytes(FILE_MAX)) } : { ok: true, kind: "file" };
}

export type Ready = { kind: Kind; name: string; ref: string };

/** Le texte envoyé : ce que la personne a écrit, puis une ligne par pièce jointe. */
export function composeMessage(text: string, items: Ready[]): string {
  const t = text.trim();
  if (items.length === 0) return t;
  const lines = items.map((a) =>
    a.kind === "image"
      ? `[Attached image: ${a.name} — Examine it with the vision_analyze tool using image_url: ${a.ref}]`
      : `[Attached file: ${a.name} — ${a.ref}]`,
  );
  return `${t || (items.every((a) => a.kind === "image") ? tr("Regarde l'image jointe.") : tr("Regarde ce que je te joins."))}\n\n${lines.join("\n")}`;
}

const LINE = /^\[Attached (image|file): (.+?) — (?:Examine it with the vision_analyze tool using image_url: )?(.+)\]$/;

/** Le texte d'une commande personnalisée (`/nom …`), que le serveur ajoute après ce qui a été écrit. */
export type CommandText = { name: string; text: string };
const COMMAND = /^(\/[\s\S]*?)\n\n\[command: ([a-z0-9-]+)\]\n([\s\S]*)$/;

/** Sépare le texte écrit de ce qui le suit : texte d'une commande, lignes de pièces jointes. */
export function splitAttachments(text: string): { body: string; items: Ready[]; command?: CommandText } {
  const { body, items } = splitFiles(text);
  const m = COMMAND.exec(body);
  return m ? { body: m[1]!, items, command: { name: m[2]!, text: m[3]! } } : { body, items };
}

function splitFiles(text: string): { body: string; items: Ready[] } {
  const lines = text.split("\n");
  const items: Ready[] = [];
  while (lines.length > 0) {
    const m = LINE.exec((lines[lines.length - 1] ?? "").trim());
    if (!m) break;
    items.unshift({ kind: m[1] as Kind, name: m[2] ?? "", ref: m[3] ?? "" });
    lines.pop();
  }
  if (items.length === 0) return { body: text, items };
  // Ce que le serveur dit à l'agent des fichiers venus de Slack ou de Teams.
  if ((lines[lines.length - 1] ?? "").startsWith("[FILES FROM A CHAT:")) lines.pop();
  return { body: lines.join("\n").trimEnd(), items };
}
