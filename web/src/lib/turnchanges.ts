import { tr } from "@/lib/i18n";
// Ce qu'un tour a modifié : les fichiers que les outils ont écrits et les changements git apparus pendant le tour.
// Estimation de lecture, pas une preuve : un outil shell peut écrire sans le dire, et git ne voit que le dépôt du
// workspace. Pures, testées dans turnchanges.test.ts.

export type GitLite = { files: Array<{ path: string }>; added: number; removed: number } | null;
export type ToolLite = { name: string; args?: unknown; status?: string };

const WRITES = /(write|edit|patch|replace|create|delete|remove|append|rename|move|str_replace|insert)/i;
const READS = /(read|list|search|grep|find|view|cat|show|get|fetch|diff|status)/i;
const KEYS = ["path", "file_path", "filepath", "file", "filename", "target", "dest", "destination"];

/** Les chemins que les outils d'écriture d'un tour ont reçus en argument (uniques, dans l'ordre). */
export function toolPaths(tools: ToolLite[]): string[] {
  const out: string[] = [];
  const add = (v: unknown) => {
    if (typeof v === "string" && v.trim() && !out.includes(v.trim())) out.push(v.trim());
  };
  for (const t of tools) {
    // Refusé ou en échec : rien n'a été écrit.
    if (t.status === "error") continue;
    if (!WRITES.test(t.name) || READS.test(t.name.replace(WRITES, ""))) continue;
    const a = t.args;
    if (a && typeof a === "object") {
      const o = a as Record<string, unknown>;
      for (const k of KEYS) add(o[k]);
      if (Array.isArray(o.paths)) o.paths.forEach(add);
    }
  }
  return out;
}

const same = (a: string, b: string): boolean => {
  const x = a.replace(/^\.?\//, "");
  const y = b.replace(/^\.?\//, "");
  return x === y || x.endsWith(`/${y}`) || y.endsWith(`/${x}`);
};

export type Changes = { files: string[]; added: number | null; removed: number | null; git: boolean };

/**
 * Les fichiers modifiés pendant le tour : ceux que git voit maintenant et qu'il ne voyait pas avant, plus ceux que
 * les outils ont écrits. Les lignes ajoutées et retirées sont la différence des totaux git avant et après. Sans git, la
 * liste vient des outils seuls et les totaux sont inconnus (null). Rend null s'il n'y a rien à dire.
 */
export function changedBy(before: GitLite, after: GitLite, touched: string[]): Changes | null {
  if (!after) {
    return touched.length ? { files: touched, added: null, removed: null, git: false } : null;
  }
  const known = new Set((before?.files ?? []).map((f) => f.path));
  const files = after.files.map((f) => f.path).filter((p) => !known.has(p) || touched.some((t) => same(t, p)));
  for (const t of touched) if (!files.some((f) => same(f, t)) && !after.files.some((f) => same(f.path, t))) files.push(t);
  if (files.length === 0) return null;
  const delta = (a: number, b: number) => (before ? Math.max(0, a - b) : null);
  return { files, added: delta(after.added, before?.added ?? 0), removed: delta(after.removed, before?.removed ?? 0), git: true };
}

/** Lignes ajoutées et retirées d'un diff unifié (hors en-têtes `+++` et `---`). */
export function countDiff(text: string): { added: number; removed: number } {
  let added = 0;
  let removed = 0;
  for (const l of text.split("\n")) {
    if (l.startsWith("+") && !l.startsWith("+++")) added++;
    else if (l.startsWith("-") && !l.startsWith("---")) removed++;
  }
  return { added, removed };
}

export function changesLine(c: Changes): string {
  const n = c.files.length;
  const base = tr("{0} fichier{1} modifié{2}", n, n > 1 ? "s" : "", n > 1 ? "s" : "");
  return c.added != null && c.removed != null && (c.added > 0 || c.removed > 0) ? `${base} · +${c.added} −${c.removed}` : base;
}
