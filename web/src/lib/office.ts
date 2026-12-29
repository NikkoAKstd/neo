import { agentName } from "./agentName";
import { tr, trn } from "./i18n";
import { liveFromRows, type LiveSession } from "./live";

// « Le bureau » : chaque agent à sa place, et ce qu'il fait maintenant. Pures, testées dans office.test.ts.

/** Une conversation dont un tour tourne, vue du bureau. */
export type Work = LiveSession & { profile: string; /** L'outil en cours ; vide : il réfléchit ou écrit. */ tool: string; /** Secondes. */ since: number; helpers: number };
export type Mood = "waiting" | "working" | "idle";
export type Desk = { name: string; label: string; mood: Mood; works: Work[]; helpers: number };

/** Les lignes de `session.active_list`, avec l'agent et l'outil de chacune. */
export function workFromRows(rows: unknown): Work[] {
  const extra = new Map((Array.isArray(rows) ? rows : []).map((r) => [(r as Record<string, unknown> | null)?.session_key, r as Record<string, unknown>]));
  return liveFromRows(rows).map((s) => {
    const r = extra.get(s.id)!;
    return {
      ...s,
      profile: typeof r.profile === "string" && r.profile ? r.profile : "default",
      tool: typeof r.tool === "string" ? r.tool : "",
      since: typeof r.started_at === "number" ? r.started_at : 0,
      helpers: typeof r.helpers === "number" ? r.helpers : 0,
    };
  });
}

/** Un bureau par agent, dans l'ordre des agents ; ce qui attend une réponse passe devant, puis le plus ancien. */
export function desksOf(agents: { name: string; display_name?: string }[], works: Work[]): Desk[] {
  const known = new Set(agents.map((a) => a.name));
  // Un agent supprimé depuis, ou pas encore dans la liste, garde une place tant qu'il travaille.
  const others = [...new Set(works.map((w) => w.profile))].filter((p) => !known.has(p)).map((name) => ({ name, display_name: undefined }));
  return [...agents, ...others].map((a) => {
    const mine = works.filter((w) => w.profile === a.name).sort((x, y) => Number(y.waiting) - Number(x.waiting) || x.since - y.since);
    return {
      name: a.name,
      label: agentName(a.name, a.display_name),
      mood: mine.some((w) => w.waiting) ? "waiting" : mine.length ? "working" : "idle",
      works: mine,
      helpers: mine.reduce((n, w) => n + w.helpers, 0),
    };
  });
}

const DOING: [RegExp, () => string][] = [
  [/^(shell_exec|process|cli_run)$/, () => tr("lance une commande")],
  [/^execute_code$/, () => tr("exécute du code")],
  [/^(read_file|list_dir|search_files|code_intel|explore)$/, () => tr("lit des fichiers")],
  [/^(write_file|patch_file)$/, () => tr("modifie un fichier")],
  [/^(web_search|x_search)$/, () => tr("cherche sur le web")],
  [/^(web_fetch|web_extract|browser)$/, () => tr("lit une page web")],
  [/^computer$/, () => tr("utilise son écran")],
  [/^(image_generate|video_generate)$/, () => tr("dessine")],
  [/^(delegate_task|fan_out|workflow)$/, () => tr("répartit le travail")],
  [/^(artifact|artifact_live)$/, () => tr("prépare un artefact")],
  [/^(todo_list|exit_plan_mode)$/, () => tr("fait son plan")],
  [/^(session_search|tool_search|skill_view|skills_list)$/, () => tr("cherche dans ses notes")],
];

/** Ce que dit la bulle d'un agent. */
export function doing(w: Work): string {
  if (w.waiting) return w.question ? tr("a une question") : tr("attend votre accord");
  if (!w.tool) return tr("réfléchit");
  return DOING.find(([re]) => re.test(w.tool))?.[1]() ?? tr("utilise {0}", w.tool.replace(/^mcp__/, "").replace(/__/g, " · "));
}

/** L'en-tête : combien attendent, sont branchés (au travail), débranchés (libres) (ce qui est nul n'est pas dit). */
export function officeSummary(desks: Desk[]): string {
  const n = (m: Mood) => desks.filter((d) => d.mood === m).length;
  return [
    n("waiting") && trn(n("waiting"), "{0} agent vous attend", "{0} agents vous attendent"),
    n("working") && trn(n("working"), "{0} agent branché", "{0} agents branchés"),
    n("idle") && trn(n("idle"), "{0} agent débranché", "{0} agents débranchés"),
  ].filter(Boolean).join(" · ");
}
