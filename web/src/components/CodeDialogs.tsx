"use client";

import { colon, tr } from "@/lib/i18n";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { copyText } from "@/lib/clipboard";
import { codeText, deleteEnvironment, emptyRow, newEnvironment, parseHosts, pastedRows, readRows, rowsOf, saveEnvironment, forgeLabel, signIn, signInPoll, type Forge, type CodeEnvironment, type CodeNetwork, type VarRow } from "@/lib/code";
import { errorText } from "@/lib/rpc";
import { askConfirm } from "./Dialogs";
import { Icon } from "./Icon";
import { Info } from "./Info";

/** Un dialogue du mode Code : Échap et un clic dehors le ferment, le focus y reste puis revient d'où il venait. */
export function CodeDialog({ title, about, wide, onClose, children }: { title: string; /** L'explication, derrière un « i » à côté du titre. */ about?: string; wide?: boolean; onClose: () => void; children: ReactNode }) {
  const box = useRef<HTMLDivElement>(null);
  const close = useRef(onClose);
  close.current = onClose;
  useEffect(() => {
    const back = document.activeElement as HTMLElement | null;
    (box.current?.querySelector<HTMLElement>("[data-first]") ?? box.current)?.focus();
    return () => back?.focus?.();
  }, []);
  return createPortal(
    <div className="pal-back" onPointerDown={(e) => e.target === e.currentTarget && close.current()}>
      <div
        ref={box}
        className={`dlg${wide ? " code-dlg" : ""}`}
        role="dialog"
        aria-modal="true"
        aria-label={title}
        tabIndex={-1}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            close.current();
          }
          if (e.key !== "Tab") return;
          const all = [...(box.current?.querySelectorAll<HTMLElement>("a[href], input, textarea, button:not(:disabled)") ?? [])];
          const [first, last] = [all[0], all[all.length - 1]];
          if (e.shiftKey && (document.activeElement === first || document.activeElement === box.current)) {
            e.preventDefault();
            last?.focus();
          } else if (!e.shiftKey && document.activeElement === last) {
            e.preventDefault();
            first?.focus();
          }
        }}
      >
        <h2>{title}{about && <>{" "}<Info about={title}>{about}</Info></>}</h2>
        {children}
      </div>
    </div>,
    document.body,
  );
}

const NETWORKS: Array<{ mode: CodeNetwork["mode"]; label: string; help: string }> = [
  { mode: "open", label: tr("Ouvert"), help: tr("Les commandes joignent tout Internet, dans les limites fixées par le serveur.") },
  { mode: "allowlist", label: tr("Liste d'hôtes"), help: tr("Seuls ces hôtes sont joignables. @npm, @pypi, @crates ou @registries désignent les registres de paquets.") },
  { mode: "deny", label: tr("Aucun"), help: tr("Les commandes n'ont pas de réseau. Le clone et les push, faits par le serveur, marchent quand même.") },
];

/** Les variables des commandes, une par ligne : nom, valeur, secret ou non. */
function VariableRows({ rows, onRows, refused }: { rows: VarRow[]; onRows: (r: VarRow[]) => void; refused?: string | null }) {
  const box = useRef<HTMLDivElement>(null);
  const set = (i: number, r: Partial<VarRow>) => onRows(rows.map((x, j) => (j === i ? { ...x, ...r } : x)));
  const focus = (row: number) => setTimeout(() => box.current?.querySelectorAll<HTMLElement>(".var-key")[row]?.focus());
  const add = () => {
    onRows([...rows, emptyRow()]);
    focus(rows.length);
  };
  const paste = (i: number, e: React.ClipboardEvent) => {
    const found = pastedRows(e.clipboardData.getData("text"));
    if (!found) return;
    e.preventDefault();
    onRows([...rows.slice(0, i), ...found.map((f, n) => (n === 0 ? { ...rows[i]!, ...f } : { ...emptyRow(), ...f })), ...rows.slice(i + 1)]);
  };
  return (
    <div className="env-field" role="group" aria-labelledby="env-vars" ref={box}>
      <span><span id="env-vars">{tr("Variables")}</span>{!refused && <>{" "}<Info about={tr("Variables")}>{tr("Un secret va dans le coffre. Les commandes le reçoivent ; il est masqué dans tout ce que l'agent lit, et un commit qui le contient n'est pas poussé.")}</Info></>}</span>
      {rows.map((r, i) => {
        const name = r.key.trim() || tr("ligne {0}", i + 1);
        return (
          <div className="var-row" key={i}>
            <input className="input mono var-key" value={r.key} placeholder="NODE_ENV" aria-label={tr("Nom de la variable, {0}", name)} spellCheck={false} autoCapitalize="none" autoComplete="off" onPaste={(e) => paste(i, e)} onChange={(e) => set(i, { key: e.target.value })} />
            <input className="input mono var-value" type={r.secret ? "password" : "text"} value={r.value} placeholder={r.kept && r.secret ? tr("Dans le coffre") : tr("Valeur")} aria-label={tr("Valeur de {0}", name)} spellCheck={false} autoCapitalize="none" autoComplete={r.secret ? "new-password" : "off"} onChange={(e) => set(i, { value: e.target.value })} />
            <label className="check var-secret">
              <input type="checkbox" checked={r.secret} disabled={!!refused && !r.secret} onChange={(e) => set(i, { secret: e.target.checked })} /> {tr("Secret")}
            </label>
            <button type="button" className="icon-btn var-del" aria-label={tr("Retirer {0}", name)} title={tr("Retirer")} onClick={() => onRows(rows.filter((_, j) => j !== i))}><Icon name="minus" size={16} /></button>
          </div>
        );
      })}
      <button type="button" className="btn sm var-add" onClick={add}><Icon name="plus" size={14} /> {tr("Ajouter une variable")}</button>
      {refused && <small>{tr("Pas de secret possible ici : {0}", codeText(refused))}</small>}
    </div>
  );
}

/** Créer ou modifier un environnement. `null` : un nouveau. */
export function EnvironmentDialog({ environment, profile, refused, onClose, onSaved, onDeleted }: {
  environment: CodeEnvironment | null;
  profile?: string;
  /** Pourquoi un secret ne peut pas être gardé ici. */
  refused?: string | null;
  onClose: () => void;
  onSaved: (e: CodeEnvironment) => void;
  onDeleted: () => void;
}) {
  const from = environment ?? newEnvironment();
  const [name, setName] = useState(from.name);
  const [mode, setMode] = useState(from.network.mode);
  const [hosts, setHosts] = useState(from.network.allow.join("\n"));
  const [rows, setRows] = useState<VarRow[]>(() => rowsOf(from));
  const [setup, setSetup] = useState(from.setup);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const save = async () => {
    const { variables, secrets, error } = readRows(rows);
    if (error) return setErr(error);
    const allow = mode === "allowlist" ? parseHosts(hosts) : [];
    if (mode === "allowlist" && allow.length === 0) return setErr(tr("Donnez au moins un hôte, ou choisissez « Aucun »."));
    setBusy(true);
    setErr("");
    try {
      onSaved(await saveEnvironment({ id: from.id, name: name.trim(), network: { mode, allow }, variables, secrets, setup }, profile));
    } catch (e) {
      setErr(errorText(e));
      setBusy(false);
    }
  };
  const remove = async () => {
    if (!(await askConfirm({ title: tr("Supprimer l'environnement « {0} » ?", from.name), help: tr("Les outils et les paquets installés dedans sont effacés."), ok: tr("Supprimer"), danger: true }))) return;
    try {
      await deleteEnvironment(from.id, profile);
      onDeleted();
    } catch (e) {
      setErr(errorText(e));
    }
  };
  return (
    <CodeDialog wide title={environment ? tr("Environnement « {0} »", environment.name) : tr("Nouvel environnement")} about={tr("Ce qui reste d'une session à l'autre : le réseau, les variables et ce qui est installé. Le code, lui, est cloné à neuf à chaque session.")} onClose={onClose}>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          e.stopPropagation();
          void save();
        }}
      >
        <label>
          {tr("Nom")}
          <input data-first className="input" value={name} maxLength={60} required onChange={(e) => setName(e.target.value)} />
        </label>
        <div className="env-field">
          <span><span id="env-net">{tr("Réseau des commandes")}</span>{" "}<Info about={tr("Réseau des commandes")}>{NETWORKS.map((n) => <span className="info-line" key={n.mode}><b>{n.label}</b>{colon()}{n.help}</span>)}</Info></span>
          <div className="seg" role="radiogroup" aria-labelledby="env-net">
            {NETWORKS.map((n) => (
              <button key={n.mode} type="button" role="radio" aria-checked={mode === n.mode} onClick={() => setMode(n.mode)}>{n.label}</button>
            ))}
          </div>
          {mode === "allowlist" && <textarea className="input mono" rows={2} value={hosts} aria-label={tr("Hôtes autorisés")} placeholder={"@npm\napi.example.com"} spellCheck={false} onChange={(e) => setHosts(e.target.value)} />}
        </div>
        <VariableRows rows={rows} onRows={setRows} refused={refused} />
        <div className="env-field">
          <span className="label-row"><label htmlFor="env-setup">{tr("Script de préparation")}</label><Info about={tr("Script de préparation")}>{tr("Lancé dans chaque nouveau clone, avant le premier message. Cinq minutes au plus.")}</Info></span>
          <textarea id="env-setup" className="input mono" rows={3} value={setup} placeholder={"npm ci"} spellCheck={false} autoCapitalize="none" onChange={(e) => setSetup(e.target.value)} />
        </div>
        <div className="card-actions">
          {err && <span className="dlg-error" role="alert">{err}</span>}
          {environment && <button type="button" className="btn ghost env-del" disabled={busy} onClick={() => void remove()}><Icon name="trash" size={15} /> {tr("Supprimer")}</button>}
          <button type="button" className="btn" onClick={onClose}>{tr("Annuler")}</button>
          <button type="submit" className="btn primary" disabled={busy || !name.trim()}>{environment ? tr("Enregistrer") : tr("Créer l'environnement")}</button>
        </div>
      </form>
    </CodeDialog>
  );
}

/** Connexion à une forge par code : la personne le tape chez elle, la page attend la réponse. */
export function SignInDialog({ forge, onClose, onDone }: { forge: Forge; onClose: () => void; onDone: () => void }) {
  const name = forgeLabel(forge);
  const [step, setStep] = useState<{ code: string; url: string; interval: number } | null>(null);
  const [err, setErr] = useState("");
  const [copied, setCopied] = useState(false);
  const done = useRef(onDone);
  done.current = onDone;
  const asked = useRef(false);
  useEffect(() => {
    // Une seule demande de code, même si React monte le composant deux fois en développement.
    if (asked.current) return;
    asked.current = true;
    signIn(forge).then(
      (r) => setStep({ code: r.user_code, url: r.url, interval: r.interval }),
      (e) => setErr(errorText(e)),
    );
  }, [forge]);
  useEffect(() => {
    if (!step || err) return;
    const t = setInterval(() => {
      signInPoll(forge).then(
        (r) => r.done && done.current(),
        (e) => setErr(errorText(e)),
      );
    }, step.interval * 1000);
    return () => clearInterval(t);
  }, [forge, step, err]);
  return (
    <CodeDialog title={tr("Se connecter avec {0}", name)} onClose={onClose}>
      {err ? (
        <p className="dlg-error" role="alert">{err}</p>
      ) : !step ? (
        <p className="muted"><span className="spinner" aria-hidden="true" />{" "}{tr("Demande d'un code à {0}…", name)}</p>
      ) : (
        <div className="signin">
          <p className="muted small">{tr("Tapez ce code sur {0}.", name)}</p>
          <output className="signin-code">{step.code}</output>
          <div className="code-acts">
            <a className="btn primary" href={step.url} target="_blank" rel="noreferrer" onClick={() => void copyText(step.code).then(setCopied)}>{tr("Copier le code et ouvrir {0}", name)}</a>
          </div>
          <p className="muted small" role="status"><span className="spinner" aria-hidden="true" />{" "}{copied ? tr("Code copié. En attente de votre accord sur {0}…", name) : tr("En attente de votre accord sur {0}…", name)}</p>
        </div>
      )}
      <div className="card-actions">
        <button type="button" className="btn" onClick={onClose}>{err ? tr("Fermer") : tr("Annuler")}</button>
      </div>
    </CodeDialog>
  );
}
