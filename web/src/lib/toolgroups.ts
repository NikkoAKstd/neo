import { decimal } from "./numbers";
import { tr, trn } from "@/lib/i18n";
// Regroupe les appels d'outils consécutifs d'une conversation : une suite de deux outils ou plus devient une
// ligne (« 7 outils · 4,2 s · 1 échec ») qui s'ouvre au clic. Pures, testées dans toolgroups.test.ts.

import { interviewResult, isInterviewCall } from "./interviews";
import type { Item } from "./conversation";

export type ToolItem = Extract<Item, { kind: "tool" }>;
export type Block = { kind: "item"; item: Item } | { kind: "tools"; id: number; tools: ToolItem[] };

/** Le plan (`todo_list`), les artefacts (`artifact`) et une interview créée ont leur propre carte : jamais dans un groupe d'outils. */
const own = (i: Item) => i.kind === "tool" && (i.name === "todo_list" || i.name === "artifact" || (isInterviewCall(i.name) && !!interviewResult(i.result)));

export function groupItems(items: Item[]): Block[] {
  const out: Block[] = [];
  let run: ToolItem[] = [];
  const flush = () => {
    if (run.length === 1) out.push({ kind: "item", item: run[0]! });
    else if (run.length > 1) out.push({ kind: "tools", id: run[0]!.id, tools: run });
    run = [];
  };
  for (const it of items) {
    if (it.kind === "tool" && !own(it)) run.push(it);
    else {
      flush();
      out.push({ kind: "item", item: it });
    }
  }
  flush();
  return out;
}

export type GroupSummary = {
  count: number;
  failed: number;
  running: ToolItem | null;
  seconds: number;
  /** Les noms les plus fréquents, avec leur nombre : « read_file ×3, bash ×2 ». */
  names: string;
};

export function summarize(tools: ToolItem[]): GroupSummary {
  const counts = new Map<string, number>();
  let seconds = 0;
  let failed = 0;
  let running: ToolItem | null = null;
  for (const t of tools) {
    counts.set(t.name, (counts.get(t.name) ?? 0) + 1);
    seconds += t.durationS ?? 0;
    if (t.status === "error") failed++;
    if (t.status === "running") running = t;
  }
  const top = [...counts.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
  const shown = top.slice(0, 3).map(([n, c]) => (c > 1 ? `${n} ×${c}` : n));
  if (top.length > 3) shown.push(`+${top.length - 3}`);
  return { count: tools.length, failed, running, seconds, names: shown.join(", ") };
}


/** « 7 outils · 4,2 s · 1 échec » ; un outil en cours remplace la durée, qui n'est pas encore connue. */
export function summaryLine(s: GroupSummary): string {
  const parts = [tr("{0} outils", s.count)];
  if (s.running) parts.push(tr("en cours"));
  else if (s.seconds > 0) parts.push(`${decimal(s.seconds)} s`);
  if (s.failed > 0) parts.push(trn(s.failed, "{0} échec", "{0} échecs"));
  return parts.join(" · ");
}
