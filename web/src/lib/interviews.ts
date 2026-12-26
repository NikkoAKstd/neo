import { apiJson, HttpError, httpOrigin } from "./api";
import { tr } from "./i18n";
import { parseLink } from "./shares";

// L'interview : l'agent pose des questions, par un lien, à quelqu'un qui n'a pas de compte ; une réponse par lien.

export const INTERVIEW_TOOL = "interview";
/** Appelé directement, ou par `tool_call` quand l'outil n'est décrit au modèle que sur demande. */
export const isInterviewCall = (name: string): boolean => name === INTERVIEW_TOOL || name === "tool_call";

export type Interview = {
  id: string;
  title: string;
  who: string;
  created_at: number;
  expires_at: number;
  opened_at: number | null;
  answered_at: number | null;
  /** Le lien, tant qu'il attend une réponse. */
  path?: string;
};
export type InterviewQuestion = { question: string; choices: string[]; many: boolean };
export type InterviewPage =
  | { answered: true; title: string }
  | { answered: false; title: string; who: string; intro: string; questions: InterviewQuestion[]; expires_at: number };

const of = (session: string) => `/api/sessions/${encodeURIComponent(session)}/interviews`;
export const listInterviews = (session: string) => apiJson<{ interviews: Interview[] }>(of(session)).then((r) => r.interviews);
export const removeInterview = (session: string, id: string) => apiJson<{ ok: true }>(`${of(session)}/${encodeURIComponent(id)}`, { method: "DELETE" });

async function call(hash: string, init: RequestInit = {}): Promise<Response | null> {
  const link = parseLink(hash);
  if (!link) return null;
  const headers = { Authorization: `Bearer ${link.secret}`, ...(init.body ? { "Content-Type": "application/json" } : {}) };
  const res = await fetch(`${httpOrigin()}/api/interviews/${link.id}`, { ...init, headers, credentials: "omit", cache: "no-store" });
  return res.status === 404 ? null : res;
}

/** Les questions d'un lien ; `null` : il est fini, retiré ou incomplet. Sans compte : le secret du lien suffit. */
export async function openInterview(hash: string): Promise<InterviewPage | null> {
  const res = await call(hash);
  if (!res) return null;
  if (!res.ok) throw new HttpError(`HTTP ${res.status}`, res.status, null);
  return (await res.json()) as InterviewPage;
}

/** Envoie les réponses. `gone` : le lien ne marche plus ; `taken` : quelqu'un a déjà répondu. */
export async function sendAnswers(hash: string, answers: string[]): Promise<"ok" | "gone" | "taken"> {
  const res = await call(hash, { method: "POST", body: JSON.stringify({ answers }) });
  if (!res) return "gone";
  if (res.status === 409) return "taken";
  if (!res.ok) throw new HttpError(`HTTP ${res.status}`, res.status, null);
  return "ok";
}

export type Draft = { picked: string[]; text: string };

/** Une réponse : les choix cochés, puis ce qui a été écrit. */
export const answerOf = (d: Draft): string => [d.picked.join(", "), d.text.trim()].filter(Boolean).join(" — ");

/** Cocher un choix : il remplace l'autre, sauf si plusieurs sont permis. */
export function pick(d: Draft, choice: string, many: boolean): Draft {
  if (d.picked.includes(choice)) return { ...d, picked: d.picked.filter((c) => c !== choice) };
  return { ...d, picked: many ? [...d.picked, choice] : [choice] };
}

/** Ce que rend l'outil : l'interview créée, ou `null` (refus, erreur). */
export function interviewResult(result: unknown): Pick<Interview, "id" | "title" | "who"> | null {
  let v: unknown = result;
  if (v && typeof v === "object" && typeof (v as { output?: unknown }).output === "string") v = (v as { output: string }).output;
  if (typeof v === "string") {
    try {
      v = JSON.parse(v);
    } catch {
      return null;
    }
  }
  const i = (v as { interview?: Partial<Interview> } | null)?.interview;
  return i && typeof i.id === "string" && typeof i.title === "string" ? { id: i.id, title: i.title, who: typeof i.who === "string" ? i.who : "" } : null;
}

const ANSWERS = /^\[INTERVIEW ANSWERS ([0-9a-f]+): (.+?) answered "([^"]*)"\.[^\]]*\]\n/;

/** Un message posé par le serveur : les réponses d'une interview. `null` : un message de la personne. */
export function interviewAnswers(text: string): { label: string; body: string } | null {
  const m = ANSWERS.exec(text);
  if (!m) return null;
  const end = text.indexOf(`[END INTERVIEW ANSWERS ${m[1]}]`);
  const who = m[2] === "Someone" ? tr("Quelqu'un") : m[2]!;
  return { label: tr("{0} a répondu à « {1} »", who, m[3]!), body: text.slice(m[0].length, end < 0 ? undefined : end).trim().replaceAll("(no answer)", tr("(sans réponse)")) };
}
