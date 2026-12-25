// Mode Code : une session liée à un dépôt GitHub ou GitLab, une branche et un environnement (voir crates/server/src/code). Le
// serveur clone, pousse et ouvre la PR ; le dossier de travail est détruit avec la session. Fonctions pures testées dans
// code.test.ts.

import { gateway } from "./gateway";
import { tr, trn } from "./i18n";
import { errorText, rpc } from "./rpc";

export type CodeNetwork = { mode: "open" | "allowlist" | "deny"; allow: string[] };
export type CodeEnvironment = { id: string; name: string; network: CodeNetwork; variables: Record<string, string>; /** Noms seulement : les valeurs restent dans le coffre. */ secrets: string[]; setup: string };
export type CodeRepo = { name: string; private: boolean; default_branch: string; description: string; can_push: boolean };
export type Forge = "github" | "gitlab";
/** Notre accès à une forge. */
export type CodeForge = {
  forge: Forge;
  /** D'où vient l'accès : la connexion de la personne, ou le secret partagé. */
  access: "sign_in" | "secret" | null;
  account: string | null;
  error: string | null;
  can_sign_in: boolean;
  secret_names: string[];
  web_url: string;
};
export type CodeStatus = {
  enabled: boolean;
  git?: boolean;
  /** Pourquoi le démon d'outils ne peut pas déballer un dépôt ; `null` : il le peut. */
  tools_refused?: string | null;
  /** Pourquoi un environnement ne peut pas garder de secret ; `null` : il le peut. */
  secrets_refused?: string | null;
  branch_prefix?: string;
  forges?: CodeForge[];
};
export type CodeChanges = {
  current_branch: string;
  uncommitted: number;
  unpushed: number;
  added: number;
  removed: number;
  files: Array<{ path: string; added: number; removed: number }>;
  more_files: boolean;
};
/** Le suivi de la PR : `null` quand elle n'est pas suivie. */
export type CodeWatch = {
  state: "watching" | "paused" | "merged" | "closed";
  /** L'agent pousse et répond sans demander. */
  auto: boolean;
  passed: number;
  failing: number;
  pending: number;
  /** Commentaires laissés de côté : leurs auteurs n'écrivent pas dans ce dépôt. */
  ignored: number;
  rounds: number;
  max_rounds: number;
  error: string;
  checked_at: number;
};
/** Où en est la session : ce que rend `code.state`, et `session.info` (sans `changes`). */
export type CodeInfo = {
  /** `propriétaire/nom` sur GitHub, `gitlab:groupe/…/nom` sur GitLab. */
  repo: string;
  base_branch: string;
  work_branch: string;
  environment: { id: string; name: string };
  state: "pending" | "preparing" | "ready" | "failed" | "dropping";
  /** L'étape en préparation, la raison d'un échec, ou ce dont le script de préparation s'est plaint. */
  detail: string;
  pr_url: string | null;
  repo_url: string;
  can_watch?: boolean;
  /** L'issue pour laquelle la session a été ouverte. */
  issue?: { number: number; url: string };
  watch?: CodeWatch | null;
  /** La PR d'une autre personne, que la session relit ; `ready` : le brouillon n'est pas vide. */
  review?: { number: number; title: string; author: string; comments: number; ready: boolean; sent_at: number };
  changes?: CodeChanges;
  changes_error?: string;
};
export type CodeSessionRow = {
  id: string;
  title: string | null;
  repo: string;
  base_branch: string;
  work_branch: string;
  state: CodeInfo["state"];
  pr_url: string | null;
  last_active: number;
};

/** Un commentaire du brouillon : sa ligne est la dernière de `excerpt`. */
export type ReviewComment = { id: number; place: string; excerpt: string[]; body: string };
export type ReviewDraft = { number: number; title: string; author: string; summary: string; comments: ReviewComment[]; sent_at: number };
export type OpenPull = { number: number; title: string; author: string; draft: boolean };
/** Le brouillon tel que la personne le voit ; ce que l'agent a ajouté entre-temps n'y est pas, et n'est pas envoyé. */
export type EditedReview = { summary: string; comments: Array<{ id: number; body: string }>; removed: number[] };

/** Un dépôt dont les issues étiquetées ouvrent une session, et ce que sont devenues les dernières. */
export type IssueWatch = {
  id: string;
  repo: string;
  label: string;
  profile: string;
  /** Vide : la branche par défaut du dépôt. */
  branch: string;
  environment: string;
  login: string;
  auto: boolean;
  error: string;
  checked_at: number;
  /** L'adresse que la forge appelle, complète si le serveur connaît son nom public. */
  hook: string | null;
  recent: Array<{
    number: number;
    title: string;
    state: "refused" | "opened" | "started" | "pull";
    by: string;
    session_id: string | null;
    pr_url: string | null;
    url: string;
    started_at: number;
  }>;
};
export type IssueWatches = { enabled: boolean; hooks?: boolean; interval_s: number; max_per_day: number; watches: IssueWatch[] };

/** Les trois choix d'une session à venir. */
export type CodeDraft = { /** Une PR à relire (adresse, `propriétaire/nom#12`, ou numéro dans `repo`) au lieu d'une branche. */ pull?: string; repo?: string; branch?: string; environment?: string; /** Branches où Neo ne travaille pas directement. */ guarded?: string[] };

/** Un échange avec la forge (clone, push) peut durer : au-delà du délai normal d'un appel. */
const SLOW_MS = 330_000;

/** Un appel `code.*`, dont le refus est dit dans la langue de l'interface. */
async function call<T>(method: string, params: Record<string, unknown> = {}, slow = false): Promise<T> {
  try {
    return await (slow ? gateway().call<T>(method, params, SLOW_MS) : rpc<T>(method, params));
  } catch (e) {
    throw new Error(codeText(errorText(e)));
  }
}

const inProfile = (profile?: string): Record<string, unknown> => (profile ? { profile } : {});

export const codeStatus = () => call<CodeStatus>("code.status");
export const codeRepos = (query = "") => call<{ repos: CodeRepo[] }>("code.repos", { query }).then((r) => r.repos);
export const codeBranches = (repo: string, query = "") => call<{ branches: string[]; default_branch: string; protected: string[] }>("code.branches", { repo, query });
export const codeSessions = () => call<{ sessions: CodeSessionRow[] }>("code.sessions").then((r) => r.sessions);
export const codeEnvironments = (profile?: string) => call<{ environments: CodeEnvironment[] }>("code.environments", inProfile(profile)).then((r) => r.environments);
export const saveEnvironment = (e: Omit<CodeEnvironment, "secrets"> & { secrets: Record<string, string | null> }, profile?: string) =>
  call<{ environment: CodeEnvironment }>("code.environment.save", { ...inProfile(profile), ...e }).then((r) => r.environment);
export const deleteEnvironment = (id: string, profile?: string) => call<{ deleted: boolean }>("code.environment.delete", { ...inProfile(profile), id });
export const codeState = (session_id: string, changes: boolean) => call<{ code: CodeInfo }>("code.state", { session_id, changes }).then((r) => r.code);
export const codePrepare = (session_id: string) => call<{ code: CodeInfo }>("code.prepare", { session_id }, true).then((r) => r.code);
export const codeDiff = (session_id: string, path: string) => call<{ diff: string }>("code.diff", { session_id, path }).then((r) => r.diff);
export const codePush = (session_id: string, message?: string) => call<{ result: string }>("code.push", { session_id, message }, true).then((r) => r.result);
export const codeFetch = (session_id: string) => call<{ result: string }>("code.fetch", { session_id }, true).then((r) => r.result);
export const codePull = (session_id: string, p: { title: string; body: string; draft: boolean; message?: string }) =>
  call<{ url: string }>("code.pull_request", { session_id, ...p }, true).then((r) => r.url);
export const codeWatch = (session_id: string, on: boolean, auto = false) => call<{ code: CodeInfo }>("code.watch", { session_id, on, auto }, true).then((r) => r.code);
export const codePulls = (repo: string) => call<{ pulls: OpenPull[] }>("code.pulls", { repo }).then((r) => r.pulls);
export const codeReview = (session_id: string) => call<{ review: ReviewDraft }>("code.review", { session_id }).then((r) => r.review);
export const saveReview = (session_id: string, r: EditedReview) => call<{ review: ReviewDraft }>("code.review.save", { session_id, ...r }).then((x) => x.review);
export const sendReview = (session_id: string, r: EditedReview) => call<{ sent: number }>("code.review.send", { session_id, ...r }, true).then((x) => x.sent);
export const codeIssues = () => call<IssueWatches>("code.issues");
export const saveIssueWatch = (w: Pick<IssueWatch, "repo" | "label" | "branch" | "environment" | "auto">, profile?: string) => call<{ id: string }>("code.issues.save", { ...inProfile(profile), ...w });
export const deleteIssueWatch = (id: string) => call<{ deleted: boolean }>("code.issues.delete", { id });
/** Le secret n'est que dans cette réponse. */
export const issueHook = (id: string, open: boolean) => call<{ hook: string | null; secret?: string }>("code.issues.hook", { id, open });
export const signIn = (forge: Forge) => call<{ user_code: string; url: string; interval: number; expires_in: number }>("code.sign_in", { forge });
export const signInPoll = (forge: Forge) => call<{ done: boolean; account?: string }>("code.sign_in.poll", { forge });
export const signOut = (forge: Forge) => call<{ signed_out: boolean }>("code.sign_out", { forge });

const GITLAB = "gitlab:";

export const forgeOf = (repo: string): Forge => (repo.startsWith(GITLAB) ? "gitlab" : "github");
export const forgeLabel = (f: Forge): string => (f === "gitlab" ? "GitLab" : "GitHub");
/** « GitHub » ou « GitLab », pour ce dépôt. */
export const forgeName = (repo: string): string => forgeLabel(forgeOf(repo));
/** Comment sa forge appelle une demande de fusion ; féminin dans les deux cas. */
export const pullWord = (repo: string): string => (forgeOf(repo) === "gitlab" ? "MR" : "PR");
/** Le chemin du dépôt, sans la marque de sa forge. */
export const repoPath = (repo: string): string => (repo.startsWith(GITLAB) ? repo.slice(GITLAB.length) : repo);

/** Le nom du dépôt sans son propriétaire ni ses groupes : ce qui tient dans une pastille. */
export const shortRepo = (name: string): string => name.slice(name.lastIndexOf("/") + 1);

/** Une forge répond-elle à notre accès ? */
export const codeReady = (s: CodeStatus | null): boolean => !!s?.forges?.some((f) => f.access && !f.error);

/** Le travail se fait-il sur une branche créée par Neo ? Oui si la branche choisie est la branche par défaut ou protégée. */
export const makesBranch = (d: CodeDraft): boolean => !!d.branch && !!d.guarded?.includes(d.branch);

/** Prête à partir ? Les trois champs sont remplis. */
export const draftReady = (d: CodeDraft | undefined): boolean => !!d?.pull || (!!d?.repo && !!d.branch && !!d.environment);

/** Ce texte désigne-t-il une PR ou une MR (son adresse, `propriétaire/nom#12`, `groupe/nom!12`) ? Alors son nom court. */
export function pullAsked(text: string): string | null {
  const t = text.trim();
  const url = /^https?:\/\/[^/]+\/(.+?)\/(pull|-\/merge_requests)\/(\d+)([/?#].*)?$/.exec(t);
  if (url) return `${url[1]}${url[2] === "pull" ? "#" : "!"}${url[3]}`;
  return /^(gitlab:)?[\w.-]+(\/[\w.-]+)+[#!]\d+$/.test(t) ? repoPath(t) : null;
}

/** « PR #12 » ou « MR !12 » d'après son adresse, ou null. */
export function pullLabel(url: string | null | undefined): string | null {
  const m = /\/(pull|-\/merge_requests)\/(\d+)$/.exec(url ?? "");
  return m && (m[1] === "pull" ? `PR #${m[2]}` : `MR !${m[2]}`);
}

const NOTICE = /^\[(Pull request #|Merge request !)(\d+)\] (.+)/;

/** Le message par lequel le suivi d'une PR relance l'agent, en une ligne ; `null` : un message de la personne. */
export function pullNotice(text: string): { pull: string; what: string } | null {
  const m = NOTICE.exec(text);
  if (!m) return null;
  const news = [
    /The checks failed on `/.test(m[3]!) && tr("contrôles en échec"),
    /It conflicts with `/.test(m[3]!) && tr("conflit avec la branche de base"),
    /New comments: /.test(m[3]!) && tr("nouveaux commentaires"),
  ].filter(Boolean);
  return news.length ? { pull: `${m[1]![0] === "M" ? "MR !" : "PR #"}${m[2]}`, what: news.join(", ") } : null;
}

/** Le titre d'un message que le mode Code a écrit à la place de la personne (suivi d'une PR, issue confiée) ; `null` : elle l'a écrit. */
export function codeNotice(text: string): string | null {
  const issue = /^\[Issue #(\d+)\] Someone who can write/.exec(text)?.[1];
  if (issue) return tr("Issue #{0} : confiée à Neo par son étiquette", issue);
  const pr = pullNotice(text);
  return pr && tr("{0} : {1}", pr.pull, pr.what);
}

/** Ce que le suivi a vu à son dernier passage. */
export function watchText(w: CodeWatch, pull: string): string {
  if (w.state === "merged") return tr("La {0} est fusionnée.", pull);
  if (w.state === "closed") return tr("La {0} a été fermée sans fusion.", pull);
  if (w.state === "paused") return tr("Suivi en pause : {0} sans vous. Écrivez à l'agent, ou reprenez.", trn(w.max_rounds, "{0} tour", "{0} tours"));
  if (w.error) return tr("Le dernier passage a échoué : {0}", codeText(w.error));
  const parts = [
    w.failing > 0 && trn(w.failing, "{0} contrôle en échec", "{0} contrôles en échec"),
    w.pending > 0 && tr("{0} en cours", w.pending),
    w.passed > 0 && trn(w.passed, "{0} réussi", "{0} réussis"),
    w.ignored > 0 && trn(w.ignored, "{0} commentaire extérieur ignoré", "{0} commentaires extérieurs ignorés"),
  ].filter(Boolean);
  return parts.length ? `${parts.join(", ")}.` : tr("aucun contrôle pour l'instant.");
}

const UNPUSHED = "unpushed work: ";

/** Le serveur refuse-t-il de détruire un travail qui n'est pas poussé ? */
export const isUnpushed = (message: string): boolean => message.includes(UNPUSHED);

/** Une ligne du formulaire des variables. `kept` : le nom sous lequel le coffre garde déjà sa valeur, qui ne revient jamais ici. */
export type VarRow = { key: string; value: string; secret: boolean; kept?: string };

export const emptyRow = (): VarRow => ({ key: "", value: "", secret: false });

export const rowsOf = (e: Pick<CodeEnvironment, "variables" | "secrets">): VarRow[] => [
  ...Object.entries(e.variables).map(([key, value]) => ({ key, value, secret: false })),
  ...e.secrets.map((key) => ({ key, value: "", secret: true, kept: key })),
];

/** Le contenu d'un `.env` collé (lignes vides et `#` ignorées, `export` et guillemets admis) ; `null` : ce n'en est pas un. */
export function pastedRows(text: string): Array<Pick<VarRow, "key" | "value">> | null {
  const rows: Array<Pick<VarRow, "key" | "value">> = [];
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line.startsWith("#")) continue;
    const m = /^(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*)$/.exec(line);
    if (!m) return null;
    const quoted = /^(["'])(.*)\1$/.exec(m[2]!);
    rows.push({ key: m[1]!, value: quoted ? quoted[2]! : m[2]! });
  }
  return rows.length ? rows : null;
}

/** Sous cette longueur le serveur ne pourrait pas masquer la valeur : elle ressemblerait à n'importe quel mot. */
const MIN_SECRET = 8;

/** Ce que les lignes demandent au serveur, ou la première erreur. Un secret `null` garde sa valeur. */
export function readRows(rows: VarRow[]): { variables: Record<string, string>; secrets: Record<string, string | null>; error: string | null } {
  const variables: Record<string, string> = {};
  const secrets: Record<string, string | null> = {};
  const stop = (error: string) => ({ variables, secrets, error });
  for (const r of rows) {
    const key = r.key.trim();
    if (!key && !r.value) continue;
    if (!key) return stop(tr("Une variable a une valeur mais pas de nom."));
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(key)) return stop(tr("« {0} » n'est pas un nom de variable : des lettres, des chiffres et _, sans commencer par un chiffre.", key));
    if (key in variables || key in secrets) return stop(tr("« {0} » est là deux fois.", key));
    if (!r.secret) variables[key] = r.value;
    else if (!r.value && r.kept === key) secrets[key] = null;
    else if (!r.value) return stop(tr("Tapez la valeur du secret « {0} ».", key));
    else if ([...r.value].length < MIN_SECRET) return stop(tr("« {0} » est trop court pour être masqué : un secret a au moins {1} caractères.", key, MIN_SECRET));
    else secrets[key] = r.value;
  }
  return { variables, secrets, error: null };
}

/** Hôtes séparés par des espaces, des virgules ou des retours à la ligne. */
export const parseHosts = (text: string): string[] => [...new Set(text.split(/[\s,]+/).filter(Boolean))];

export const newEnvironment = (): CodeEnvironment => ({ id: "", name: "", network: { mode: "open", allow: [] }, variables: {}, secrets: [], setup: "" });

/** Ce que fait le serveur pendant la préparation du dossier. */
export function stepText(c: Pick<CodeInfo, "state" | "detail">): string {
  if (c.state === "preparing" && c.detail === "setup") return tr("Script de préparation en cours…");
  return tr("Clone du dépôt…");
}

/** Les refus du serveur (écrits en anglais) ; un texte inconnu s'affiche tel quel. */
export function codeText(text: string): string {
  // Les deux forges disent la même chose : « {0} » est la leur, « pr » le nom de leur demande de fusion.
  const lab = /\bGitLab\b|\bmerge request\b/.test(text);
  const on = forgeLabel(lab ? "gitlab" : "github");
  const pr = lab ? "MR" : "PR";
  const t = text.replace(/\bgitlab:/g, "").replace(/\bGitLab\b/g, "GitHub").replace(/\bmerge request\b/g, "pull request");
  const fixed: Record<string, string> = {
    "GitHub refused the token: it is wrong, expired or revoked": tr("{0} refuse le jeton : il est faux, expiré ou révoqué.", on),
    "GitHub refused the token for this repository": tr("{0} refuse le jeton pour ce dépôt.", on),
    "GitHub refused: the token may not write to this repository": tr("{0} refuse : le jeton n'a pas le droit d'écrire dans ce dépôt.", on),
    "GitHub's request limit is reached: retry later": tr("La limite de requêtes de {0} est atteinte : réessayez plus tard.", on),
    "GitHub did not answer in time": tr("{0} n'a pas répondu à temps.", on),
    "GitHub cannot be reached from this server": tr("Ce serveur ne joint pas {0}.", on),
    "this session is still working: stop it first": tr("Cette session travaille encore : arrêtez-la d'abord."),
    "the agent is still working: wait for the end of its turn": tr("L'agent travaille encore : attendez la fin de son tour."),
    "this branch has no pull request yet": tr("Cette branche n'a pas encore de {0}.", pr),
    "this pull request is closed": tr("Cette {0} est fermée.", pr),
    "the pull request has changed: fetch it, then read the draft again": tr("La {0} a changé : récupérez les nouveautés, puis relisez le brouillon.", pr),
    "there is nothing to send": tr("Il n'y a rien à envoyer."),
    "a pull request is given by its address, or as owner/name#12": tr("Donnez l'adresse de la {0}, ou propriétaire/nom#12.", pr),
    "git is not installed on the server": tr("git n'est pas installé sur le serveur."),
    "git is not installed where the tools run": tr("git n'est pas installé sur la machine où tournent les outils."),
    "an environment already has this name": tr("Un environnement porte déjà ce nom."),
    "the sign-in was refused on GitHub": tr("La connexion a été refusée sur {0}.", on),
    "the code expired: start again": tr("Le code a expiré : recommencez."),
    "security.redact_tool_output is off: the agent would read them": tr("le masquage des secrets est coupé (security.redact_tool_output), l'agent les lirait."),
    "no key configured (set vault.key_file or the NEO_VAULT_KEY environment variable)": tr("le coffre n'a pas de clé. Posez NEO_VAULT_KEY (32 octets en base64), puis redémarrez le serveur."),
    "this access cannot push to this repository": tr("Cet accès ne peut pas écrire dans ce dépôt."),
    "inbound webhooks are off on this server (cron.hooks.enabled)": tr("Les webhooks entrants sont désactivés sur ce serveur (cron.hooks.enabled)."),
    "the folder is on another branch": tr("Le dossier est sur une autre branche : demandez à l'agent d'y revenir."),
  };
  if (fixed[t]) return fixed[t];
  const forms: Array<[RegExp, (a: string, b: string) => string]> = [
    // La seconde forme est celle que gardent les sessions ouvertes avant que le serveur ne l'explique.
    [/^the tool service may not cut neo's own git off|network isolation the policy requires/, () => tr("le service des outils n'a pas le droit d'isoler le git de neo du réseau. Sur le serveur, lancez « sudo ./install.sh update --tools-namespaces allow », puis réessayez.")],
    [/^the tool daemon (?:is not available|did not answer)/, () => tr("le démon d'outils ne répond pas.")],
    [/^(\d+) sessions were opened for issues in the last 24 hours/, (a) => tr("{0} sessions ont été ouvertes en 24 heures pour des issues (code.issues.max_per_day) : les suivantes attendent.", a)],
    [/^no GitHub access: .* secret (.+)$/, (a) => tr("Pas d'accès à {0} : connectez-vous, ou posez le secret {1}.", on, a.replace(" or ", tr(" ou ")))],
    [/^no access to GitHub or GitHub: .* secret (.+)$/, (a) => tr("Pas d'accès à GitHub ni à GitLab : connectez-vous, ou posez le secret {0}.", a.replaceAll(" or ", tr(" ou ")))],
    [/^the sign-in with GitHub has ended: sign in again$/, () => tr("La connexion à {0} est terminée : reconnectez-vous.", on)],
    [/^GitHub refused the pull request: /, () => tr("{0} refuse la {1} : le jeton n'a pas le droit d'en ouvrir une ici.", on, pr)],
    [/^(\S+) does not exist, or the token cannot see it$/, (a) => tr("{0} n'existe pas, ou le jeton ne le voit pas.", a)],
    [/^(\S+) has no branch (\S+)( any more)?$/, (a, b) => tr("{0} n'a pas de branche {1}.", a, b)],
    [/^(\d+) commit\(s\) pushed to (\S+) on .*$/, (a, b) => tr("{0} sur {1}.", trn(+a, "{0} commit envoyé", "{0} commits envoyés"), b)],
    [/^nothing to push: (\S+) is up to date on GitHub$/, (a) => tr("Rien à pousser : {0} est à jour sur {1}.", a, on)],
    [/^this session was opened before neo could follow a pull request/, () => tr("Cette session date d'avant le suivi des {0} : ouvrez-en une nouvelle sur la même branche.", pr)],
    [/^GitHub refused: the token has no right for this/, () => tr("{0} refuse : le jeton n'a pas ce droit (lire les {1}, leurs contrôles et leurs commentaires).", on, pr)],
    [/^unpushed work: (\d+) file\(s\) not committed, (\d+) commit\(s\) not pushed$/, (a, b) => `${[+a > 0 && trn(+a, "{0} fichier sans commit", "{0} fichiers sans commit"), +b > 0 && trn(+b, "{0} commit non poussé", "{0} commits non poussés")].filter(Boolean).join(", ")}.`],
    [/^(\d+) open session\(s\) use this environment: archive them first$/, (a) => trn(+a, "{0} session ouverte utilise cet environnement : terminez-la d'abord.", "{0} sessions ouvertes utilisent cet environnement : terminez-les d'abord.")],
    [/^not pushed: (.+) holds a secret of the environment;.*$/, (a) => tr("Rien n'est poussé : {0} contient un secret de l'environnement. Demandez à l'agent de le retirer des commits.", a)],
    [/^secrets cannot be kept: (.+)$/, (a) => tr("Le secret ne peut pas être gardé : {0}", codeText(a))],
    [/^GitHub refused: the branch has commits this session does not have\..*$/, () => tr("{0} refuse : la branche a des commits que cette session n'a pas. Récupérez-les, puis demandez à l'agent de les fusionner.", on)],
  ];
  for (const [re, f] of forms) {
    const m = re.exec(t);
    if (m) return f(m[1] ?? "", m[2] ?? "");
  }
  return text;
}

const LAST = "neo.code.last";

/** Le dernier choix fait dans ce navigateur, pour ne pas tout redire à chaque session. */
export function lastChoice(): CodeDraft {
  try {
    const v = JSON.parse(localStorage.getItem(LAST) ?? "{}") as CodeDraft;
    const text = (x: unknown) => (typeof x === "string" && x ? x : undefined);
    return { repo: text(v.repo), branch: text(v.branch), environment: text(v.environment), guarded: Array.isArray(v.guarded) ? v.guarded.filter((g) => typeof g === "string") : undefined };
  } catch {
    return {};
  }
}

export function rememberChoice(d: CodeDraft): void {
  try {
    localStorage.setItem(LAST, JSON.stringify(d));
  } catch {
    /* sans stockage, le choix ne survit pas à la page */
  }
}
