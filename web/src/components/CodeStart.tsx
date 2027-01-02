"use client";

import { colon, tr, trn } from "@/lib/i18n";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import {
  codeBranches, codeEnvironments, codeRepos, codeSessions, codeStatus, codeReady, codeText, draftReady, forgeLabel, forgeOf, makesBranch, pullLabel, rememberChoice, repoPath, shortRepo, signOut,
  type CodeDraft, type CodeEnvironment, type CodeForge, type CodeRepo, type CodeSessionRow, type CodeStatus, type Forge,
} from "@/lib/code";
import { errorText } from "@/lib/rpc";
import { ago } from "@/lib/sessions";
import { useLive } from "@/lib/useLive";
import { useConv } from "@/lib/useConversation";
import { CodeIssues } from "./CodeIssues";
import { ReviewStart } from "./CodeReview";
import { EnvironmentDialog, SignInDialog } from "./CodeDialogs";
import { useBarMenu } from "./ComposerControls";
import { Icon, type IconName } from "./Icon";
import { Menu, type MenuItem } from "./Menu";
import { Info } from "./Info";

/** L'accès à GitHub et à GitLab, relu à la demande (après une connexion). */
export function useCodeStatus(on: boolean): { status: CodeStatus | null; reload: () => void } {
  const [status, setStatus] = useState<CodeStatus | null>(null);
  const [n, setN] = useState(0);
  useEffect(() => {
    if (!on) return;
    let live = true;
    codeStatus().then(
      (s) => live && setStatus(s),
      () => live && setStatus({ enabled: false }),
    );
    return () => {
      live = false;
    };
  }, [on, n]);
  return { status, reload: useCallback(() => setN((x) => x + 1), []) };
}

/** Un champ du lanceur : une pastille qui dit le choix, et ouvre la liste. */
function Pick({ icon, name, value, title, disabled, className, children }: {
  icon: IconName;
  /** Ce que l'on choisit : lu avec la valeur, et affiché tant qu'il n'y en a pas. */
  name: string;
  value?: string;
  title?: string;
  disabled?: boolean;
  className?: string;
  children: (close: () => void) => ReactNode;
}) {
  const { open, setOpen, wrap, onKeyDown } = useBarMenu(disabled);
  return (
    <span className={`pick ${className ?? ""}`} ref={wrap} onKeyDown={onKeyDown}>
      <button type="button" className={`pick-btn${open ? " open" : ""}${value ? "" : " todo"}`} aria-haspopup="dialog" aria-expanded={open} aria-label={value ? `${name}${colon()}${value}` : name} title={title ?? value} disabled={disabled} onClick={() => setOpen((o) => !o)}>
        <Icon name={icon} size={15} />
        <span className="pick-v">{value || name}</span>
        <Icon name="chevronDown" size={13} />
      </button>
      {open && (
        <div className="pick-pop bar-menu" role="dialog" aria-label={name}>
          {children(() => setOpen(false))}
        </div>
      )}
    </span>
  );
}

type Row = { id: string; label: string; hint?: string; icon?: IconName; badge?: string };

/** Une liste cherchable : la recherche part au serveur, après une courte pause de frappe. */
export function Search({ placeholder, load, current, empty, onPick }: {
  placeholder: string;
  load: (query: string) => Promise<Row[]>;
  current?: string;
  empty: string;
  onPick: (r: Row) => void;
}) {
  const [q, setQ] = useState("");
  const [rows, setRows] = useState<Row[] | null>(null);
  const [err, setErr] = useState("");
  const field = useRef<HTMLInputElement>(null);
  const loader = useRef(load);
  loader.current = load;
  useEffect(() => field.current?.focus({ preventScroll: true }), []);
  useEffect(() => {
    let on = true;
    const t = setTimeout(
      () =>
        loader.current(q.trim()).then(
          (r) => on && (setRows(r), setErr("")),
          (e) => on && (setRows([]), setErr(errorText(e))),
        ),
      q ? 250 : 0,
    );
    return () => {
      on = false;
      clearTimeout(t);
    };
  }, [q]);
  return (
    <>
      <input
        ref={field}
        className="input pick-search"
        type="search"
        value={q}
        placeholder={placeholder}
        aria-label={placeholder}
        autoCapitalize="none"
        autoCorrect="off"
        spellCheck={false}
        onChange={(e) => setQ(e.target.value)}
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing || e.key !== "Enter") return;
          e.preventDefault();
          if (rows?.[0]) onPick(rows[0]);
        }}
      />
      <div className="pick-list">
        {rows === null && <p className="pick-note"><span className="spinner" aria-hidden="true" />{" "}{tr("Chargement…")}</p>}
        {err && <p className="pick-note error" role="alert">{err}</p>}
        {rows?.length === 0 && !err && <p className="pick-note">{empty}</p>}
        {rows?.map((r) => (
          <button key={r.id} type="button" className="pick-row" aria-current={r.id === current ? "true" : undefined} onClick={() => onPick(r)}>
            {r.icon && <Icon name={r.icon} size={15} />}
            <span className="pick-main">
              <span>{r.label}</span>
              {r.hint && <small>{r.hint}</small>}
            </span>
            {r.badge && <span className="tag">{r.badge}</span>}
            {r.id === current && <Icon name="check" size={15} />}
          </button>
        ))}
      </div>
    </>
  );
}

/** Les trois champs au-dessus de la saisie : environnement, dépôt, branche. */
export function CodePicks({ value, profile, status, disabled, onChange }: {
  value: CodeDraft;
  profile?: string;
  status: CodeStatus | null;
  disabled?: boolean;
  onChange: (d: CodeDraft) => void;
}) {
  const [envs, setEnvs] = useState<CodeEnvironment[]>([]);
  const [edit, setEdit] = useState<CodeEnvironment | "new" | null>(null);
  const [err, setErr] = useState("");
  const now = useRef(value);
  now.current = value;
  const change = (patch: CodeDraft) => {
    const next = { ...now.current, ...patch };
    now.current = next;
    rememberChoice(next);
    onChange(next);
  };
  const ready = codeReady(status);

  const loadEnvs = useCallback(
    () =>
      codeEnvironments(profile).then(
        (l) => {
          setEnvs(l);
          // Un environnement supprimé, ou celui d'un autre agent : le dernier utilisé prend sa place.
          if (!l.some((e) => e.id === now.current.environment)) change({ environment: l[0]?.id });
        },
        (e) => setErr(errorText(e)),
      ),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [profile],
  );
  useEffect(() => {
    if (!disabled) void loadEnvs();
  }, [loadEnvs, disabled]);

  const pickRepo = (name: string, branch: string) => {
    setErr("");
    change({ repo: name, branch, guarded: [branch] });
    // Les branches protégées changent ce que l'on annonce, pas ce que fait le serveur.
    codeBranches(name).then(
      (b) => now.current.repo === name && change({ guarded: [...new Set([b.default_branch, ...b.protected])] }),
      (e) => setErr(errorText(e)),
    );
  };
  const env = envs.find((e) => e.id === value.environment);
  return (
    <div className="code-picks">
      <div className="pick-line" role="group" aria-label={tr("Où travailler")}>
        <Pick icon="layers" name={tr("Environnement")} value={env?.name} disabled={disabled} className="env">
          {(close) => (
            <>
              <p className="pick-head">{tr("Environnement")}</p>
              <div className="pick-list">
                {envs.map((e) => (
                  <div key={e.id} className="pick-pair">
                    <button type="button" className="pick-row" aria-current={e.id === value.environment ? "true" : undefined} onClick={() => (change({ environment: e.id }), close())}>
                      <Icon name="layers" size={15} />
                      <span className="pick-main">
                        <span>{e.name}</span>
                        <small>{envSummary(e)}</small>
                      </span>
                      {e.id === value.environment && <Icon name="check" size={15} />}
                    </button>
                    <button type="button" className="icon-btn" aria-label={tr("Modifier {0}", e.name)} title={tr("Modifier")} onClick={() => (close(), setEdit(e))}>
                      <Icon name="pencil" size={15} />
                    </button>
                  </div>
                ))}
              </div>
              <button type="button" className="pick-row add" onClick={() => (close(), setEdit("new"))}>
                <Icon name="plus" size={15} />
                <span className="pick-main">{tr("Nouvel environnement")}</span>
              </button>
            </>
          )}
        </Pick>
        <Pick icon="repo" name={tr("Dépôt")} value={value.repo && shortRepo(value.repo)} title={value.repo && repoPath(value.repo)} disabled={disabled || !ready} className="repo">
          {(close) => (
            <Search
              placeholder={tr("Chercher un dépôt, ou propriétaire/nom")}
              current={value.repo}
              empty={tr("Aucun dépôt de ce nom n'est accessible avec cet accès.")}
              load={(q) => codeRepos(q).then(repoRows)}
              onPick={(r) => (pickRepo(r.id, (r as RepoRow).branch), close())}
            />
          )}
        </Pick>
        <Pick icon="branch" name={tr("Branche")} value={value.branch} disabled={disabled || !ready || !value.repo} className="branch">
          {(close) => (
            <Search
              placeholder={tr("Chercher une branche")}
              current={value.branch}
              empty={tr("Aucune branche ne commence par ce texte.")}
              load={(q) =>
                codeBranches(value.repo ?? "", q).then((b) =>
                  b.branches.map((n) => ({ id: n, label: n, icon: "branch" as const, badge: n === b.default_branch ? tr("par défaut") : b.protected.includes(n) ? tr("protégée") : undefined })),
                )
              }
              onPick={(r) => (change({ branch: r.id }), close())}
            />
          )}
        </Pick>
      </div>
      {err ? (
        <p className="pick-under error" role="alert">{err}</p>
      ) : (
        draftReady(value) && (
          <p className="pick-under">
            {makesBranch(value)
              ? tr("Neo travaille sur une nouvelle branche, créée à partir de {0}.", value.branch ?? "")
              : tr("Neo travaille directement sur {0}.", value.branch ?? "")}
          </p>
        )
      )}
      {edit && (
        <EnvironmentDialog
          environment={edit === "new" ? null : edit}
          profile={profile}
          refused={status?.secrets_refused}
          onClose={() => setEdit(null)}
          onSaved={(e) => {
            setEdit(null);
            change({ environment: e.id });
            void loadEnvs();
          }}
          onDeleted={() => {
            setEdit(null);
            void loadEnvs();
          }}
        />
      )}
    </div>
  );
}

/** Un dépôt à choisir, hors du lanceur. */
export function RepoSearch({ placeholder, before, onPick }: { placeholder?: string; /** Ce que le texte désigne d'autre qu'un dépôt. */ before?: (q: string) => Row[] | null; onPick: (name: string) => void }) {
  return (
    <Search
      placeholder={placeholder ?? tr("Chercher un dépôt, ou propriétaire/nom")}
      empty={tr("Aucun dépôt de ce nom n'est accessible avec cet accès.")}
      load={async (q) => before?.(q) ?? repoRows(await codeRepos(q))}
      onPick={(r) => onPick(r.id)}
    />
  );
}

const upper = (t: string) => t.charAt(0).toUpperCase() + t.slice(1);

type RepoRow = Row & { branch: string };
/** Les dépôts trouvés ; la forge n'est dite que si la liste mêle les deux. */
function repoRows(l: CodeRepo[]): RepoRow[] {
  const both = new Set(l.map((r) => forgeOf(r.name))).size > 1;
  return l.map((r) => ({
    id: r.name,
    label: repoPath(r.name),
    hint: [both && forgeLabel(forgeOf(r.name)), r.description].filter(Boolean).join(" · ") || undefined,
    icon: "repo",
    badge: r.can_push ? (r.private ? tr("privé") : undefined) : tr("lecture seule"),
    branch: r.default_branch,
  }));
}

/** Un environnement en quelques mots : réseau, variables, script. */
function envSummary(e: CodeEnvironment): string {
  const n = Object.keys(e.variables).length;
  return [
    e.network.mode === "open" ? tr("réseau ouvert") : e.network.mode === "deny" ? tr("sans réseau") : trn(e.network.allow.length, "{0} hôte autorisé", "{0} hôtes autorisés"),
    n > 0 && trn(n, "{0} variable", "{0} variables"),
    e.secrets.length > 0 && trn(e.secrets.length, "{0} secret", "{0} secrets"),
    e.setup.trim() && tr("script de préparation"),
  ]
    .filter(Boolean)
    .join(", ");
}

/** Les comptes connectés, un seul menu pour les deux forges. */
function Accounts({ forges, onSignIn, onSignOut }: { forges: CodeForge[]; onSignIn: (f: Forge) => void; onSignOut: (f: Forge) => void }) {
  const router = useRouter();
  const on = forges.filter((f) => f.access && f.account);
  if (!on.length) return null;
  const names = [...new Set(on.map((f) => f.account))].join(", ");
  const items: MenuItem[] = forges.flatMap((f, i): MenuItem[] => {
    const name = forgeLabel(f.forge);
    const own = f.access === "sign_in";
    return [
      ...(i > 0 ? [{ kind: "separator" as const }] : []),
      ...(f.can_sign_in
        ? [{ label: own ? tr("Changer de compte {0}", name) : tr("Se connecter avec {0}", name), icon: "refresh" as const, onSelect: () => onSignIn(f.forge) }]
        : f.access
          ? [{ label: tr("{0} : secret partagé du serveur", name), icon: "shield" as const, disabled: true, onSelect: () => undefined }]
          : [{ label: tr("Connecter {0}", name), icon: "plus" as const, onSelect: () => router.push("/settings/?tab=config") }]),
      ...(own ? [{ label: tr("Déconnecter {0}", name), icon: "close" as const, onSelect: () => onSignOut(f.forge) }] : []),
    ];
  });
  return (
    <Menu
      label={tr("Comptes : {0}", on.map((f) => `${forgeLabel(f.forge)} ${f.account}`).join(", "))}
      className="code-account"
      trigger={<><Icon name="user" size={15} /> {names}</>}
      items={items}
    />
  );
}

/** Ce qui manque pour commencer : aucun accès (`broken` absent), ou une forge qui refuse le sien. */
function NoAccess({ forges, broken, onSignIn, onRetry }: { forges: CodeForge[]; broken?: CodeForge; onSignIn: (f: Forge) => void; onRetry: () => void }) {
  const open = forges.filter((f) => f.can_sign_in);
  const names = forges.map((f) => f.secret_names[0]).join(tr(" ou "));
  return (
    <section className="code-access">
      <h2>
        {broken ? tr("{0} ne répond pas à cet accès", forgeLabel(broken.forge)) : tr("Connectez GitHub ou GitLab pour commencer")}{" "}
        <Info about={tr("Votre accès")}>{tr("Votre accès reste chiffré sur le serveur. L'agent ne le voit jamais : c'est le serveur qui clone et qui pousse.")}</Info>
      </h2>
      {broken?.error && <p role="alert">{codeText(broken.error)}</p>}
      {!open.length && <p>{tr("Posez un jeton dans le secret {0}.", names)}</p>}
      {forges.filter((f) => !f.can_sign_in).map((f) => (
        <p key={f.forge} className="muted small">
          {tr("Pour que chacun se connecte avec son compte {0}, un administrateur indique une application OAuth dans Réglages › Configuration ({1}).", forgeLabel(f.forge), f.forge === "gitlab" ? "code.gitlab.client_id" : "code.client_id")}
        </p>
      ))}
      <div className="code-acts">
        {open.map((f, i) => (
          <button key={f.forge} type="button" className={`btn${i ? "" : " primary"}`} onClick={() => onSignIn(f.forge)}>{tr("Se connecter avec {0}", forgeLabel(f.forge))}</button>
        ))}
        <Link className={`btn${open.length ? " ghost" : " primary"}`} href="/settings/?tab=config">{tr("Ouvrir les secrets")}</Link>
        {!open.length && <button type="button" className="btn ghost" onClick={onRetry}>{tr("Revérifier")}</button>}
      </div>
    </section>
  );
}

/** L'accueil du mode Code : l'accès à une forge s'il manque, sinon les sessions ouvertes. */
export function CodeHome({ open, status, onAccess }: { open: boolean; status: CodeStatus | null; onAccess: () => void }) {
  const conv = useConv();
  const live = useLive();
  const [rows, setRows] = useState<CodeSessionRow[] | null>(null);
  const [err, setErr] = useState("");
  const [signing, setSigning] = useState<Forge | null>(null);
  useEffect(() => {
    if (!open) return;
    let on = true;
    codeSessions().then(
      (l) => on && setRows(l),
      (e) => on && (setRows([]), setErr(errorText(e))),
    );
    return () => {
      on = false;
    };
  }, [open, live]);
  if (!open || !status) return <p className="muted pad"><span className="spinner" aria-hidden="true" />{" "}{tr("Chargement…")}</p>;
  if (!status.enabled) return <p className="muted pad">{tr("Le mode Code est éteint sur ce serveur (code.enabled).")}</p>;
  const forges = status.forges ?? [];
  const ready = codeReady(status);
  const broken = forges.filter((f) => f.error);
  return (
    <div className="code-home">
      <div className="code-intro">
        <Info about={tr("Mode Code")} text={tr("Comment ça marche ?")}>{tr("Chaque session travaille dans une copie neuve d'un dépôt GitHub ou GitLab. Le dossier est détruit à la fin ; ce qui est poussé reste.")}</Info>
        <Accounts forges={forges} onSignIn={setSigning} onSignOut={(f) => void signOut(f).then(onAccess, (e) => setErr(errorText(e)))} />
      </div>
      {status.git === false && <p className="error">{tr("git n'est pas installé sur le serveur.")}</p>}
      {status.tools_refused && (
        <section className="code-access" role="alert">
          <h2>{tr("Un réglage manque sur le serveur")}</h2>
          <div className="code-acts">
            <button type="button" className="btn primary" onClick={onAccess}>{tr("Revérifier")}</button>
            <Info about={tr("Un réglage manque sur le serveur")} text={tr("Comment le régler ?")}>{upper(codeText(status.tools_refused))}</Info>
          </div>
        </section>
      )}
      {broken.map((f) => (
        <NoAccess key={f.forge} forges={[f]} broken={f} onSignIn={setSigning} onRetry={onAccess} />
      ))}
      {!ready && !broken.length && <NoAccess forges={forges} onSignIn={setSigning} onRetry={onAccess} />}
      {err && <p className="error" role="alert">{err}</p>}
      <div className="code-more">
        {ready && !status.tools_refused && <ReviewStart onError={setErr} />}
        <CodeIssues ready={ready} onSession={(id, title) => void conv.resume(id, title).catch((e: unknown) => setErr(errorText(e)))} />
      </div>
      {rows && rows.length > 0 && (
        <ul className="code-rows" aria-label={tr("Sessions de code")}>
          {rows.map((r) => {
            const s = live.find((l) => l.id === r.id);
            const pr = pullLabel(r.pr_url);
            return (
              <li key={r.id}>
                <button type="button" className="code-row" onClick={() => void conv.resume(r.id, r.title ?? "").catch((e: unknown) => setErr(errorText(e)))}>
                  <span className="code-row-main">
                    <strong>{r.title || tr("Session sans titre")}</strong>
                    <span className="code-ref"><span>{shortRepo(r.repo)}</span><Icon name="branch" size={13} /><span className="b">{r.work_branch}</span></span>
                  </span>
                  <span className="code-row-side">
                    {s?.waiting ? <span className="live-tag ask">{tr("Attend votre réponse")}</span> : s ? <span className="live-tag run">{tr("En cours…")}</span> : r.state === "failed" ? <span className="tag bad">{tr("Échec du clone")}</span> : <span className="muted small">{ago(r.last_active)}</span>}
                    {pr && <span className="tag">{pr}</span>}
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
      )}
      {rows?.length === 0 && ready && !status.tools_refused && (
        <p className="code-none">{tr("Choisissez un dépôt, puis décrivez le travail.")}</p>
      )}
      {signing && <SignInDialog forge={signing} onClose={() => setSigning(null)} onDone={() => (setSigning(null), onAccess())} />}
    </div>
  );
}
