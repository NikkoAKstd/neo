import { kindLabel } from "./artifacts";
import { apiJson } from "./api";
import type { Entry } from "./palette";
import { tr } from "./i18n";
import { ago, snippetParts } from "./sessions";

// La recherche partout (`GET /api/search`) : un résultat du serveur devient une ligne de la palette.

export type Found = {
  conversations: { id: string; title: string; snippet: string; source: string; archived: boolean; at: number }[];
  artifacts: { id: string; title: string; kind: string; snippet: string; at: number }[];
  tasks: { id: string; board: string; title: string; status: string; snippet: string; at: number }[];
  memories: { file: string; profile: string; snippet: string }[];
};
export type FoundDocument = { project_id: string; project: string; path: string; page: number | null; snippet: string };

export const NOTHING: Found = { conversations: [], artifacts: [], tasks: [], memories: [] };
/** En dessous, tout correspondrait. */
export const MIN_LETTERS = 2;

export const searchAll = (q: string, signal?: AbortSignal) => apiJson<Found>(`/api/search?${new URLSearchParams({ q, limit: "6" })}`, { signal });
export const searchDocuments = (q: string, profile: string, signal?: AbortSignal) =>
  apiJson<{ documents: FoundDocument[]; late: number }>(`/api/search/documents?${new URLSearchParams({ q, profile })}`, { signal });

/** Une ligne trouvée : ce qu'elle montre et où elle mène. */
export type Hit = Entry & { icon: "chat" | "artifact" | "kanban" | "brain" | "file"; snippet: string; /** La page à ouvrir ; sans elle, la ligne s'ouvre à sa façon. */ href?: string };

const p = (o: Record<string, string>) => new URLSearchParams(o).toString();

export function hits(f: Found): Hit[] {
  return [
    ...f.conversations.map<Hit>((c) => ({ id: `s:${c.id}`, label: c.title || c.id, hint: c.archived ? tr("archivée") : ago(c.at), group: tr("Dans vos conversations"), icon: "chat", snippet: c.snippet })),
    ...f.artifacts.map<Hit>((a) => ({ id: `a:${a.id}`, label: a.title, hint: `${kindLabel(a.kind)} · ${ago(a.at)}`, group: tr("Dans vos artefacts"), icon: "artifact", snippet: a.snippet, href: `/artifacts/?${p({ id: a.id })}` })),
    ...f.tasks.map<Hit>((t) => ({ id: `t:${t.id}`, label: t.title, hint: t.board === "default" ? "" : t.board, group: tr("Dans vos tâches"), icon: "kanban", snippet: t.snippet, href: `/kanban/?${p({ board: t.board, id: t.id })}` })),
    ...f.memories.map<Hit>((m, i) => ({
      id: `m:${m.profile}:${m.file}:${i}`,
      label: snippetParts(m.snippet).map((x) => x.text).join(""),
      hint: m.profile === "default" ? "" : m.profile,
      group: tr("Dans la mémoire"),
      icon: "brain",
      snippet: "",
      href: `/memory/?${p({ tab: m.file, profile: m.profile })}`,
    })),
  ];
}

export const documentHits = (list: FoundDocument[]): Hit[] =>
  list.map((d, i) => ({
    id: `d:${d.project_id}:${i}`,
    label: d.path.slice(d.path.lastIndexOf("/") + 1),
    hint: [d.project, d.page ? tr("p. {0}", d.page) : ""].filter(Boolean).join(" · "),
    group: tr("Dans les documents de vos projets"),
    icon: "file",
    snippet: d.snippet,
    href: `/projects/?${p({ id: d.project_id })}`,
  }));
