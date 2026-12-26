"use client";

import { useState, type FormEvent, type ReactNode } from "react";
import { tr, trn } from "@/lib/i18n";
import { addCalendar, imapHost, removeCalendar, removeMail, setMail, sourceError, type OracleSources } from "@/lib/oracle";
import { CodeDialog } from "./CodeDialogs";
import { Icon } from "./Icon";
import { Info } from "./Info";

/** Le formulaire d'une source : le serveur l'essaie avant de la garder. */
function SourceForm({ title, about, send, onDone, onClose, children }: { title: string; about: string; send: () => Promise<string>; onDone: (said: string) => void; onClose: () => void; children: ReactNode }) {
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const submit = (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setErr("");
    send().then(onDone, (x: unknown) => {
      setErr(sourceError(x));
      setBusy(false);
    });
  };
  return (
    <CodeDialog title={title} about={about} onClose={onClose}>
      <form className="oracle-source" onSubmit={submit}>
        {children}
        {err && <p className="error small" role="alert">{err}</p>}
        <div className="card-actions">
          <button type="button" className="btn" onClick={onClose}>{tr("Annuler")}</button>
          <button type="submit" className="btn primary" disabled={busy}>{busy ? tr("Essai…") : tr("Ajouter")}</button>
        </div>
      </form>
    </CodeDialog>
  );
}

function CalendarForm({ onDone, onClose }: { onDone: (said: string) => void; onClose: () => void }) {
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  return (
    <SourceForm
      title={tr("Ajouter un agenda")}
      about={tr("Google Agenda : Paramètres de l'agenda › Adresse secrète au format iCal. Outlook : Calendriers partagés › Publier. iCloud : Partager › Calendrier public. Nextcloud : Copier le lien d'abonnement. L'adresse est gardée dans le coffre : qui la connaît lit l'agenda.")}
      send={async () => trn((await addCalendar(name, url)).events, "Agenda ajouté · {0} rendez-vous cette semaine", "Agenda ajouté · {0} rendez-vous cette semaine")}
      onDone={onDone}
      onClose={onClose}
    >
      <label className="field">
        <span>{tr("Nom")}</span>
        <input className="input" data-first required maxLength={60} placeholder={tr("Perso")} value={name} onChange={(e) => setName(e.target.value)} />
      </label>
      <label className="field">
        <span>{tr("Adresse iCal")}</span>
        <input className="input" required type="password" autoComplete="off" placeholder="https://…/basic.ics" value={url} onChange={(e) => setUrl(e.target.value)} />
      </label>
    </SourceForm>
  );
}

function MailForm({ onDone, onClose }: { onDone: (said: string) => void; onClose: () => void }) {
  const [user, setUser] = useState("");
  const [host, setHost] = useState<string | null>(null);
  const [password, setPassword] = useState("");
  const shown = host ?? imapHost(user);
  return (
    <SourceForm
      title={tr("Ajouter une boîte mail")}
      about={tr("Neo ouvre la boîte de réception en lecture seule (IMAP) : il n'envoie rien, ne déplace rien, et un message lu ici reste non lu chez vous. Gmail, iCloud, Yahoo et Fastmail demandent un mot de passe d'application, à créer dans les réglages de sécurité du compte. Les comptes Microsoft n'acceptent plus de mot de passe : ils ne marchent pas ici.")}
      send={async () => trn((await setMail({ host: shown, user, password })).unread, "Boîte ajoutée · {0} message non lu", "Boîte ajoutée · {0} messages non lus")}
      onDone={onDone}
      onClose={onClose}
    >
      <label className="field">
        <span>{tr("Adresse e-mail")}</span>
        <input className="input" data-first required autoComplete="off" inputMode="email" value={user} onChange={(e) => setUser(e.target.value)} />
      </label>
      <label className="field">
        <span>{tr("Mot de passe d'application")}</span>
        <input className="input" required type="password" autoComplete="new-password" value={password} onChange={(e) => setPassword(e.target.value)} />
      </label>
      <label className="field">
        <span>{tr("Serveur IMAP")}</span>
        <input className="input" required autoComplete="off" value={shown} onChange={(e) => setHost(e.target.value)} />
      </label>
    </SourceForm>
  );
}

/** « Votre journée » : les agendas et la boîte mail qu'Oracle lit pour le brief. */
export function OracleDay({ sources, onSaved }: { sources: OracleSources; onSaved: () => void }) {
  const [open, setOpen] = useState<"calendar" | "mail" | null>(null);
  const [said, setSaid] = useState("");
  const [err, setErr] = useState("");
  const done = (m: string) => {
    setOpen(null);
    setErr("");
    setSaid(m);
    onSaved();
  };
  const remove = (p: Promise<unknown>) => p.then(() => done(""), (e: unknown) => setErr(sourceError(e)));
  const rows = [
    ...sources.calendars.map((c) => ({ key: c.id, icon: "calendar" as const, name: c.name, gone: () => removeCalendar(c.id) })),
    ...(sources.mail ? [{ key: "mail", icon: "mail" as const, name: sources.mail.user, gone: removeMail }] : []),
  ];
  return (
    <section className="oracle-day" data-tour="oracle-day" aria-label={tr("Votre journée")}>
      <span className="label-row">
        <span>{tr("Votre journée")}</span>
        <Info about={tr("Votre journée")}>{tr("Le brief commence par vos rendez-vous et vos messages non lus, et Oracle peut les consulter quand vous lui parlez. Rien n'est envoyé ni modifié ; il n'écrit que des brouillons, si vous le permettez. Ce qu'il lit part au modèle de l'agent d'Oracle. Le premier ajout ouvre une nouvelle conversation.")}</Info>
      </span>
      {rows.length > 0 && (
        <ul className="oracle-sources">
          {rows.map((r) => (
            <li key={r.key}>
              <Icon name={r.icon} size={16} />
              <span>{r.name}</span>
              <button type="button" className="icon-btn" aria-label={tr("Retirer {0}", r.name)} title={tr("Retirer {0}", r.name)} onClick={() => void remove(r.gone())}><Icon name="trash" size={16} /></button>
            </li>
          ))}
        </ul>
      )}
      <div className="oracle-row">
        <button type="button" className="btn" onClick={() => setOpen("calendar")}><Icon name="plus" size={14} /> {tr("Agenda")}</button>
        {!sources.mail && <button type="button" className="btn" onClick={() => setOpen("mail")}><Icon name="plus" size={14} /> {tr("Boîte mail")}</button>}
      </div>
      {said && <p className="muted small" role="status">{said}</p>}
      {err && <p className="error small" role="alert">{err}</p>}
      {open === "calendar" && <CalendarForm onDone={done} onClose={() => setOpen(null)} />}
      {open === "mail" && <MailForm onDone={done} onClose={() => setOpen(null)} />}
    </section>
  );
}
