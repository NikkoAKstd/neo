"use client";

import { tr } from "@/lib/i18n";
import { SectionNav } from "./settings/SectionNav";
import { useEffect, useRef, useState } from "react";
import { AnalyticsTab } from "./settings/AnalyticsTab";
import { AppearanceTab } from "./settings/AppearanceTab";
import { ConfigTab } from "./settings/ConfigTab";
import { IntegrationsTab } from "./settings/IntegrationsTab";
import { McpTab } from "./settings/McpTab";
import { OrganizationTab } from "./settings/OrganizationTab";
import { ModelsTab } from "./settings/ModelsTab";
import { PluginsTab } from "./settings/PluginsTab";
import { ProfilesTab } from "./settings/ProfilesTab";
import { ShareFolderTab } from "./settings/ShareFolderTab";
import { SkillsTab } from "./settings/SkillsTab";
import { SystemTab } from "./settings/SystemTab";
import { useNavParams } from "@/lib/urlSelection";
import { mayLeave } from "@/lib/useUnsaved";
import { gateAccount, getRole } from "@/lib/settings";
import { SETTINGS_TABS } from "@/lib/settingsTabs";

const VIEWS = {
  models: ModelsTab,
  profiles: ProfilesTab,
  skills: SkillsTab,
  mcp: McpTab,
  integrations: IntegrationsTab,
  shares: ShareFolderTab,
  plugins: PluginsTab,
  config: ConfigTab,
  analytics: AnalyticsTab,
  system: SystemTab,
  organization: OrganizationTab,
  appearance: AppearanceTab,
} as const;
const TABS = SETTINGS_TABS.map((t) => ({ ...t, view: VIEWS[t.id] }));

const KEY = "neo.settings.tab";
/** Onglets dont tout le contenu est réservé à l'administrateur (le serveur refuse le reste de toute façon). */
const ADMIN_ONLY = new Set(["shares", "config", "system", "organization"]);

export function Settings() {
  const [tab, setTab] = useState<(typeof TABS)[number]["id"]>("models");
  useEffect(() => {
    try {
      const wanted = new URLSearchParams(window.location.search).get("tab");
      const t = TABS.some((x) => x.id === wanted) ? wanted : localStorage.getItem(KEY);
      if (TABS.some((x) => x.id === t)) setTab(t as typeof tab);
    } catch {
      /* onglet par défaut */
    }
  }, []);
  // L'adresse suit l'onglet : un rechargement ou un lien partagé rouvre le bon.
  const show = (id: typeof tab) => {
    setTab(id);
    const u = new URL(window.location.href);
    u.searchParams.set("tab", id);
    window.history.replaceState(window.history.state, "", u);
    try {
      localStorage.setItem(KEY, id);
    } catch {
      /* sans mémoire */
    }
  };
  useNavParams((p) => {
    const t = TABS.find((x) => x.id === p.get("tab"));
    if (t) show(t.id);
  });
  const [gate, setGate] = useState<{ admin: boolean } | null>(null);
  useEffect(() => void gateAccount().then(setGate), []);
  const [role, setRole] = useState("admin");
  useEffect(() => {
    getRole()
      .then((r) => setRole(r.role))
      .catch(() => undefined);
  }, []);
  // Sur téléphone la rangée défile : l'onglet ouvert doit s'y voir, sinon on ne sait plus où l'on est.
  const bar = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const on = bar.current?.querySelector<HTMLElement>(".tab.on");
    if (on && bar.current) bar.current.scrollLeft = on.offsetLeft - bar.current.offsetLeft - (bar.current.clientWidth - on.clientWidth) / 2;
  }, [tab, role]);
  const tabs = TABS.filter((t) => role === "admin" || !ADMIN_ONLY.has(t.id));
  const View = tabs.find((t) => t.id === tab)?.view ?? ModelsTab;
  return (
    <section className="page wide">
      <h1 className="page-title">{tr("Réglages")}</h1>
      {gate && (
        <p>
          <a href="/_gate/">{gate.admin ? tr("Votre compte : clés d'accès, sessions, personnes") : tr("Votre compte : clés d'accès et sessions")}</a>
        </p>
      )}
      <div className="tabs" role="tablist" aria-label={tr("Réglages")} ref={bar}>
        {tabs.map((t) => (
          <button
            key={t.id}
            role="tab"
            aria-selected={tab === t.id}
            className={`tab${tab === t.id ? " on" : ""}`}
            onClick={() => tab !== t.id && void mayLeave().then((ok) => ok && show(t.id))}
          >
            {t.label}
          </button>
        ))}
      </div>
      <SectionNav key={tab}>
        <View />
      </SectionNav>
    </section>
  );
}
