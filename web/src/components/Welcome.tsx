"use client";

import { tr } from "@/lib/i18n";
import { usePathname } from "next/navigation";
import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import Link from "next/link";
import { agentName } from "@/lib/agentName";
import { apiJson } from "@/lib/api";
import { getDeployment, type Deployment } from "@/lib/governance";
import { linkParts } from "@/lib/linkify";
import { chatAccounts, connections, profiles, type Profile } from "@/lib/settings";
import { setupLeft } from "@/lib/setupLeft";

const SEEN = "neo.welcome";

const remember = () => {
  try {
    localStorage.setItem(SEEN, "1");
  } catch {
    /* without storage, the welcome may come back */
  }
};

/** The welcome of a new person (#174): what neo does here, the agents they can use, the company's word. */
export function WelcomeDialog({ deployment, onClose }: { deployment: Deployment; onClose: () => void }) {
  const [agents, setAgents] = useState<Profile[]>([]);
  const [left, setLeft] = useState<string[]>([]);
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    // Oracle has its own page and takes no request of its own here.
    profiles().then((all) => setAgents(all.filter((a) => a.name !== "oracle")), () => undefined);
    void Promise.all([connections().catch(() => []), chatAccounts().catch(() => null)]).then(([c, chat]) => setLeft(setupLeft(c, chat)));
    box.current?.focus();
  }, []);
  const first = agents.find((a) => a.preferred) ?? agents.find((a) => a.is_default) ?? agents[0];
  const example = first?.examples?.[0];
  const company = [deployment.company?.message, deployment.company?.contact && tr("Contact : {0}", deployment.company.contact)].filter((t): t is string => !!t);
  return createPortal(
    <div className="pal-back" onPointerDown={(e) => e.target === e.currentTarget && onClose()}>
      <div ref={box} className="dlg welcome" role="dialog" aria-modal="true" aria-label={tr("Bienvenue sur neo")} tabIndex={-1} onKeyDown={(e) => e.key === "Escape" && onClose()}>
        <h2>{tr("Bienvenue sur neo")}</h2>
        <p>{tr("Écrivez votre demande : un agent répond, travaille sur les fichiers que vous lui confiez, et demande votre accord avant une action à risque.")}</p>
        {company.map((line) => (
          <p key={line} className="pre" data-content>
            {linkParts(line).map((p, i) => (p.href ? <a key={i} href={p.href} target="_blank" rel="noreferrer noopener">{p.text}</a> : p.text))}
          </p>
        ))}
        {agents.length > 0 && (
          <>
            <h3>{tr("Vos agents")}</h3>
            <ul>
              {agents.map((a) => (
                <li key={a.name} data-content>
                  <b>{agentName(a.name, a.display_name)}</b>
                  {a.description && <span className="muted"> : {a.description}</span>}
                </li>
              ))}
            </ul>
          </>
        )}
        {example && (
          <p>
            {tr("Pour essayer :")} <i data-content>{example}</i>
          </p>
        )}
        {deployment.mode !== "enterprise" && (
          <>
            <h3>{tr("Pour commencer")}</h3>
            <ul>
              <li>
                <Link href="/settings/?tab=models" onClick={onClose}>
                  {tr("Choisir votre premier modèle")}
                </Link>
              </li>
              <li>
                <Link href="/projects/" onClick={onClose}>
                  {tr("Créer votre premier projet")}
                </Link>
              </li>
            </ul>
          </>
        )}
        {left.length > 0 && (
          <>
            <h3>{tr("À configurer")}</h3>
            <ul>
              {left.map((line) => (
                <li key={line}>{line}</li>
              ))}
            </ul>
            <p>
              <Link href="/settings/?tab=integrations" onClick={onClose}>
                {tr("Ouvrir les intégrations")}
              </Link>
            </p>
          </>
        )}
        <p className="muted small">{tr("Cet accueil se rouvre depuis l'Aide.")}</p>
        <div className="card-actions">
          <button type="button" className="btn primary" onClick={onClose}>
            {tr("Commencer")}
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}

/** Shown once per person, on the Chat, while they have no conversation yet. */
export function Welcome() {
  const path = usePathname();
  const [deployment, setDeployment] = useState<Deployment | null>(null);
  useEffect(() => {
    if (path !== "/") return;
    try {
      if (localStorage.getItem(SEEN)) return;
    } catch {
      return;
    }
    let live = true;
    void (async () => {
      const d = await getDeployment();
      if (d.welcome_seen) return remember();
      const { total } = await apiJson<{ total: number }>("/api/sessions?limit=1");
      if (total === 0 && live) setDeployment(d);
      else if (total > 0) remember();
    })().catch(() => undefined);
    return () => {
      live = false;
    };
  }, [path]);
  if (!deployment) return null;
  return (
    <WelcomeDialog
      deployment={deployment}
      onClose={() => {
        remember();
        void apiJson("/api/welcome", { method: "POST" }).catch(() => undefined);
        setDeployment(null);
      }}
    />
  );
}
