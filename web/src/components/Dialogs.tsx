"use client";

import { tr } from "@/lib/i18n";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

/** Un dialogue en cours : saisie d'un texte (`prompt`) ou simple confirmation (`confirm`). */
type Pending =
  | { kind: "prompt"; title: string; help?: string; label: string; value: string; ok: string; check?: (v: string) => string; done: (v: string | null) => void }
  | { kind: "confirm"; title: string; help?: string; ok: string; danger?: boolean; done: (v: boolean) => void };

export type PromptOptions = {
  title: string;
  /** Aide sous le champ (format attendu…). */
  help?: string;
  label: string;
  value?: string;
  ok?: string;
  /** Renvoie un message d'erreur, ou "" si la valeur convient : le bouton reste inactif tant qu'il y en a un. */
  check?: (value: string) => string;
};
export type ConfirmOptions = { title: string; help?: string; ok?: string; danger?: boolean };

/**
 * Remplace `window.prompt` / `window.confirm` : un dialogue de l'interface (style, validation, Entrée pour valider,
 * Échap pour annuler, focus rendu). `ask` / `confirm` renvoient une promesse ; `dialogs` est à poser dans le rendu.
 */
export function useDialogs(): {
  ask: (o: PromptOptions) => Promise<string | null>;
  confirm: (o: ConfirmOptions) => Promise<boolean>;
  dialogs: ReactNode;
} {
  const [pending, setPending] = useState<Pending | null>(null);
  const back = useRef<HTMLElement | null>(null);

  const ask = useCallback(
    (o: PromptOptions) =>
      new Promise<string | null>((done) => {
        back.current = document.activeElement as HTMLElement | null;
        setPending({ kind: "prompt", title: o.title, help: o.help, label: o.label, value: o.value ?? "", ok: o.ok ?? tr("Valider"), check: o.check, done });
      }),
    [],
  );
  const confirm = useCallback(
    (o: ConfirmOptions) =>
      new Promise<boolean>((done) => {
        back.current = document.activeElement as HTMLElement | null;
        setPending({ kind: "confirm", title: o.title, help: o.help, ok: o.ok ?? tr("Confirmer"), danger: o.danger, done });
      }),
    [],
  );

  const close = (result: string | boolean | null) => {
    if (!pending) return;
    if (pending.kind === "prompt") pending.done(typeof result === "string" ? result : null);
    else pending.done(result === true);
    setPending(null);
    back.current?.focus?.();
  };

  return { ask, confirm, dialogs: pending ? <Dialog key={pending.title} p={pending} onClose={close} /> : null };
}

/** Les dialogues de l'application, posés une fois dans la coquille ; [`askConfirm`] et [`askText`] s'en servent de partout. */
let host: { ask: (o: PromptOptions) => Promise<string | null>; confirm: (o: ConfirmOptions) => Promise<boolean> } | null = null;

export function DialogHost() {
  const { ask, confirm, dialogs } = useDialogs();
  useEffect(() => {
    host = { ask, confirm };
    return () => {
      host = null;
    };
  }, [ask, confirm]);
  return <>{dialogs}</>;
}

/** Demande confirmation, depuis n'importe quel composant ou fonction. Sans la coquille (jamais dans l'app) : non. */
export const askConfirm = (o: ConfirmOptions): Promise<boolean> => host?.confirm(o) ?? Promise.resolve(false);
/** Demande un texte ; `null` si la personne annule. */
export const askText = (o: PromptOptions): Promise<string | null> => host?.ask(o) ?? Promise.resolve(null);

function Dialog({ p, onClose }: { p: Pending; onClose: (r: string | boolean | null) => void }) {
  const [value, setValue] = useState(p.kind === "prompt" ? p.value : "");
  const box = useRef<HTMLDivElement>(null);
  const error = p.kind === "prompt" && p.check ? p.check(value) : "";
  const valid = p.kind === "confirm" || (value.trim() !== "" && !error);
  useEffect(() => {
    // Un champ à remplir prend le focus ; une confirmation, le dialogue lui-même (Entrée / Échap y fonctionnent).
    if (p.kind === "prompt") box.current?.querySelector("input")?.select();
    else box.current?.focus();
  }, [p.kind]);

  const submit = () => {
    if (!valid) return;
    onClose(p.kind === "prompt" ? value.trim() : true);
  };
  return createPortal(
    <div className="pal-back" onPointerDown={(e) => e.target === e.currentTarget && onClose(p.kind === "prompt" ? null : false)}>
      <div
        ref={box}
        className="dlg"
        role={p.kind === "confirm" ? "alertdialog" : "dialog"}
        aria-modal="true"
        aria-label={p.title}
        tabIndex={-1}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            onClose(p.kind === "prompt" ? null : false);
          } else if (e.key === "Tab") {
            // Le focus reste dans le dialogue.
            const all = [...(box.current?.querySelectorAll<HTMLElement>("input, button:not(:disabled)") ?? [])];
            const first = all[0];
            const last = all[all.length - 1];
            const at = document.activeElement;
            if (e.shiftKey && (at === first || at === box.current)) {
              e.preventDefault();
              last?.focus();
            } else if (!e.shiftKey && at === last) {
              e.preventDefault();
              first?.focus();
            }
          } else if (e.key === "Enter" && p.kind === "confirm" && !(e.target instanceof HTMLButtonElement)) {
            // Sur un bouton (« Annuler » compris), Entrée active CE bouton.
            e.preventDefault();
            submit();
          }
        }}
      >
        <h2>{p.title}</h2>
        {p.help && <p className="muted small">{p.help}</p>}
        <form
          onSubmit={(e) => {
            e.preventDefault();
            // Un dialogue ouvert depuis un formulaire ne doit pas le soumettre (les événements React remontent les portails).
            e.stopPropagation();
            submit();
          }}
        >
          {p.kind === "prompt" && (
            <label>
              {p.label}
              <input className="input" value={value} autoFocus onChange={(e) => setValue(e.target.value)} aria-invalid={error ? true : undefined} />
              {value.trim() !== "" && error && <span className="dlg-error" role="alert">{error}</span>}
            </label>
          )}
          <div className="card-actions">
            <button type={p.kind === "prompt" ? "submit" : "button"} className={`btn ${p.kind === "confirm" && p.danger ? "danger" : "primary"}`} disabled={!valid} onClick={p.kind === "confirm" ? submit : undefined}>
              {p.ok}
            </button>
            <button type="button" className="btn" onClick={() => onClose(p.kind === "prompt" ? null : false)}>
              {tr("Annuler")}
            </button>
          </div>
        </form>
      </div>
    </div>,
    document.body,
  );
}
