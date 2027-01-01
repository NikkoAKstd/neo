"use client";

import { tr } from "@/lib/i18n";
import Link from "next/link";
import { useEffect, useState } from "react";
import { getDeployment, type Deployment } from "@/lib/governance";
import { linkParts } from "@/lib/linkify";
import { NEWS, SEEN_KEY, tourHref, unread } from "@/lib/whatsnew";
import { Icon, type IconName } from "./Icon";
import { WelcomeDialog } from "./Welcome";

/** Le modèle de Neo en une page : qui travaille, sur quoi, avec qui. Rien à configurer ici, tout renvoie vers l'écran concerné. */
const STEPS: Array<{ icon: IconName; name: string; what: string; href: string; go: string }> = [
  {
    icon: "user",
    name: tr("Agent"),
    what: tr("Un assistant avec sa personnalité, sa mémoire et ses modèles. « default » existe d'emblée ; ajoutez-en pour séparer les usages (perso, travail, code)."),
    href: "/settings/?tab=profiles",
    go: tr("Gérer les agents"),
  },
  {
    icon: "folder",
    name: tr("Projet"),
    what: tr("Un dossier de votre serveur qui regroupe des conversations. Choisir un projet avant d'écrire, c'est dire à l'assistant dans quels fichiers travailler."),
    href: "/projects/",
    go: tr("Ouvrir les projets"),
  },
  {
    icon: "folderOpen",
    name: tr("Espace partagé"),
    what: tr("Le dossier de travail d'un projet quand plusieurs agents doivent y travailler, avec des droits (lecture seule ou lecture-écriture). Il se règle dans la fiche du projet. Sans équipe d'agents, vous n'en avez pas besoin."),
    href: "/projects/",
    go: tr("Ouvrir les projets"),
  },
  {
    icon: "rooms",
    name: tr("Salon"),
    what: tr("Une conversation où plusieurs agents se répondent (@nom pour interpeller l'un d'eux), éventuellement sur les fichiers d'un même espace partagé."),
    href: "/rooms/",
    go: tr("Ouvrir les salons"),
  },
];

const SETTINGS: Array<{ name: string; what: string }> = [
  { name: tr("Autonomie"), what: tr("Demander : une carte d'accord pour chaque action à risque. Équilibré : seules les actions risquées demandent. Libre : aucune carte (le plancher de sécurité reste actif).") },
  { name: tr("Effort"), what: tr("Combien le modèle réfléchit avant de répondre : plus c'est haut, plus c'est lent et coûteux.") },
  { name: tr("Valider le plan"), what: tr("L'assistant vous montre son plan et attend votre feu vert avant d'agir.") },
];

/** What the company says to its people (`enterprise.company_message`, `auth.contact`). */
function Company() {
  const [company, setCompany] = useState<Deployment["company"]>(null);
  useEffect(() => {
    getDeployment().then((d) => setCompany(d.company), () => undefined);
  }, []);
  const lines = [company?.message, company?.contact && tr("Contact : {0}", company.contact)].filter((t): t is string => !!t);
  if (!lines.length) return null;
  return (
    <section className="panel" aria-label={tr("De la part de votre entreprise")}>
      <h2 className="aide-h">{tr("De la part de votre entreprise")}</h2>
      {lines.map((line) => (
        <p key={line} className="pre" data-content>
          {linkParts(line).map((p, i) => (p.href ? <a key={i} href={p.href} target="_blank" rel="noreferrer noopener">{p.text}</a> : p.text))}
        </p>
      ))}
    </section>
  );
}

/** The welcome of a new person, opened again (`enterprise` mode). */
function WelcomeAgain() {
  const [deployment, setDeployment] = useState<Deployment | null>(null);
  const [open, setOpen] = useState(false);
  useEffect(() => {
    getDeployment().then(setDeployment, () => undefined);
  }, []);
  if (deployment?.mode !== "enterprise") return null;
  return (
    <>
      <p>
        <button type="button" className="btn" onClick={() => setOpen(true)}>
          {tr("Revoir l'accueil")}
        </button>
      </p>
      {open && <WelcomeDialog deployment={deployment} onClose={() => setOpen(false)} />}
    </>
  );
}

/** Les nouveautés, avec « Montre-moi » : ouvre l'écran et fait clignoter l'élément. Lues dès qu'on quitte la page. */
function WhatsNew() {
  const [fresh, setFresh] = useState<string[]>([]);
  useEffect(() => {
    let seen: string | null = null;
    try {
      seen = localStorage.getItem(SEEN_KEY);
    } catch {
      /* sans mémoire : tout est nouveau */
    }
    setFresh(unread(seen).map((n) => n.id));
    return () => {
      try {
        localStorage.setItem(SEEN_KEY, NEWS[0]!.id);
      } catch {
        /* sans mémoire */
      }
    };
  }, []);
  return (
    <>
      <h2 className="aide-h">{tr("Quoi de neuf")}</h2>
      <ul className="aide-news">
        {NEWS.map((n) => (
          <li key={n.id}>
            <div>
              <b>{n.title}</b> {fresh.includes(n.id) && <span className="badge">{tr("nouveau")}</span>}
              <p className="muted small">{n.what}</p>
            </div>
            <Link href={tourHref(n)} className="btn">
              {tr("Montre-moi")}
            </Link>
          </li>
        ))}
      </ul>
    </>
  );
}

export function Aide() {
  return (
    <section className="page">
      <header className="page-head">
        <div>
          <h1>{tr("Aide")}</h1>
          <p className="muted small">{tr("Une conversation s'appuie sur un agent, un projet facultatif et, si besoin, un espace partagé. Le projet est au centre : c'est lui qui dit dans quels fichiers on travaille et avec qui.")}</p>
        </div>
      </header>

      <WelcomeAgain />

      <h2 className="aide-h">{tr("Je veux…")}</h2>
      <ul className="aide-tasks">
        <li>
          <Link href="/">{tr("Discuter avec l'assistant")}</Link> <span className="muted">{tr(": écrivez dans le chat, rien d'autre à régler.")}</span>
        </li>
        <li>
          <Link href="/projects/">{tr("Travailler sur un dossier")}</Link> <span className="muted">{tr(": créez un projet, puis choisissez-le avant d'écrire.")}</span>
        </li>
        <li>
          <Link href="/rooms/">{tr("Faire parler plusieurs assistants")}</Link> <span className="muted">{tr(": entrée « Salons » du menu ; ouvrez un salon et interpellez-les par @nom.")}</span>
        </li>
        <li>
          <Link href="/kanban/">{tr("Confier une tâche et la suivre")}</Link> <span className="muted">{tr(": le tableau de tâches les répartit entre agents.")}</span>
        </li>
        <li>
          <Link href="/cron/">{tr("Répéter une consigne à heure fixe")}</Link> <span className="muted">{tr(": tâches récurrentes.")}</span>
        </li>
        <li>
          <Link href="/">{tr("Approuver depuis le téléphone")}</Link> <span className="muted">{tr(": un point sur « Chat » signale une demande en attente.")}</span>
        </li>
      </ul>

      <h2 className="aide-h">{tr("Comment ça s'organise")}</h2>
      <div className="aide-star" role="img" aria-label={tr("Le projet au centre ; autour de lui les agents qui y ont accès, ses conversations, ses salons et ses tâches récurrentes")}>
        <b className="aide-core">{tr("Projet")}</b>
        <ul>
          <li>{tr("Agents qui y ont accès")}</li>
          <li>{tr("Conversations")}</li>
          <li>{tr("Salons")}</li>
          <li>{tr("Tâches récurrentes")}</li>
        </ul>
      </div>
      <p className="muted small">{tr("Sans espace partagé, chaque agent travaille dans son propre dossier. Projets et salons ont chacun leur entrée dans le menu ; un salon créé depuis l'espace d'un projet apparaît dans la fiche de ce projet.")}</p>

      <h2 className="aide-h">{tr("Les quatre notions")}</h2>
      <ol className="aide-steps">
        {STEPS.map((s) => (
          <li key={s.name} className="aide-step">
            <span className="aide-ico">
              <Icon name={s.icon} size={18} />
            </span>
            <div>
              <h2>{s.name}</h2>
              <p>{s.what}</p>
              <Link href={s.href} className="link-btn">
                {s.go}
              </Link>
            </div>
          </li>
        ))}
      </ol>

      <h2 className="aide-h">{tr("Les réglages sous la zone de saisie")}</h2>
      <dl className="aide-defs">
        {SETTINGS.map((s) => (
          <div key={s.name}>
            <dt>{s.name}</dt>
            <dd>{s.what}</dd>
          </div>
        ))}
      </dl>
      <WhatsNew />

      <p className="muted small">
        {tr("Astuce :")}{" "}<kbd>Ctrl</kbd> <kbd>K</kbd>{" "}{tr("ouvre la palette de commandes pour aller n'importe où ou agir sans souris.")}
      </p>
    </section>
  );
}
