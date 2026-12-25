import { tr } from "@/lib/i18n";
// Les instantanés que le démon garde avant chaque écriture (`rollback.list`), regroupés par fichier : un fichier
// écrit trois fois a trois instantanés ; le plus ancien rétablit l'état d'avant la session. Pures, testées dans
// rollback.test.ts.

export type Checkpoint = { hash: string; timestamp: string; message: string };

export type FileChange = {
  path: string;
  /** L'outil de la première écriture (`write_file`, `patch_file`…). */
  tool: string;
  /** L'instantané le plus ancien : celui qui rétablit le fichier tel qu'il était avant l'agent. */
  hash: string;
  /** Combien de fois le fichier a été écrit. */
  writes: number;
  /** Horodatage de la dernière écriture (ISO). */
  last: string;
};

const num = (hash: string): number => {
  const n = Number(hash.replace(/^\D+/, ""));
  return Number.isFinite(n) ? n : Number.MAX_SAFE_INTEGER;
};

/** « write_file: src/a.rs » → l'outil et le chemin ; null si le message n'a pas cette forme. */
export function parseMessage(message: string): { tool: string; path: string } | null {
  const i = message.indexOf(": ");
  if (i <= 0) return null;
  const path = message.slice(i + 2).trim();
  return path ? { tool: message.slice(0, i), path } : null;
}

/** Un fichier par chemin, le plus récemment écrit d'abord. */
export function groupByFile(list: Checkpoint[]): FileChange[] {
  const by = new Map<string, FileChange>();
  for (const c of list) {
    const m = parseMessage(c.message);
    if (!m) continue;
    const cur = by.get(m.path);
    if (!cur) {
      by.set(m.path, { path: m.path, tool: m.tool, hash: c.hash, writes: 1, last: c.timestamp });
      continue;
    }
    cur.writes += 1;
    if (num(c.hash) < num(cur.hash)) {
      cur.hash = c.hash;
      cur.tool = m.tool;
    }
    if (c.timestamp > cur.last) cur.last = c.timestamp;
  }
  return [...by.values()].sort((a, b) => (a.last < b.last ? 1 : a.last > b.last ? -1 : 0));
}

/** « 3 fichiers modifiés » (singulier compris). */
export const filesLine = (n: number): string => (n === 0 ? tr("Aucun fichier modifié") : tr("{0} fichier{1} modifié{2}", n, n > 1 ? "s" : "", n > 1 ? "s" : ""));
