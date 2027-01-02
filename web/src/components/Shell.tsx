"use client";

import { serverInterface } from "@/lib/reasoning";
import { Welcome } from "./Welcome";
import { MaintenanceBanner } from "./MaintenanceBanner";
import { colon, tr, trn } from "@/lib/i18n";
import { cronInbox, INBOX_SEEN_EVENT } from "@/lib/cron";
import Link from "next/link";
import { usePathname, useRouter } from "next/navigation";
import { Fragment, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { friendlyDetail, isRefused, reconnectLabel, secondsLeft } from "@/lib/reconnect";
import { ConversationProvider, useConv, useConvState } from "@/lib/useConversation";
import { paletteKey } from "@/lib/shortcuts";
import { UnpushedHost } from "./CodeBar";
import { DialogHost } from "./Dialogs";
import { Icon, Mark, Mascot, type IconName } from "./Icon";
import { CommandPalette, PALETTE_EVENT } from "./CommandPalette";
import { ShortcutsSheet } from "./ShortcutsSheet";
import { TourSpot } from "./TourSpot";
import { ModsHost, ModStatusLine } from "./ModsHost";
import { ModDock } from "./ModDock";
import { useAttention } from "@/lib/useAttention";
import { announceNav } from "@/lib/urlSelection";
import { OFFLINE_PAGE } from "@/lib/offline";
import { useOfflineSince, useOfflineSync } from "@/lib/useOffline";
import { onItsPage, waitingElsewhere, waitingText, type LiveSession } from "@/lib/live";
import { refreshLive, useLive, useWatched } from "@/lib/useLive";
import { errorText } from "@/lib/rpc";
import { useConversationUrl } from "@/lib/useConversationUrl";
import { useOpenSession } from "@/lib/useOpenSession";
import { doctorChecks, FEED_SEEN_EVENT, healthSummary, listFeed, stats } from "@/lib/settings";
import { applyTheme, currentTheme, THEME_EVENT, type Theme } from "@/lib/theme";

/**
 * Les modes sont rangés par intention : le tableau de bord en tête (hors section, `group: -1`), puis converser,
 * automatiser, système. Un titre de section précède chaque changement de `group` ; `primary` marque les entrées de
 * la barre du bas sur téléphone (le reste est sous « Plus »).
 */
export type Mode = { href: string; label: string; icon: IconName; group: number; primary?: boolean; match: (p: string) => boolean };

/** Titres des groupes du rail déplié (indexés par `group`). */
export const GROUPS = [tr("Converser"), tr("Automatiser"), tr("Système")];

export const MODES: Mode[] = [
  { href: "/today/", label: tr("Dashboard"), icon: "home", group: -1, primary: true, match: (p) => p.startsWith("/today") },
  { href: "/", label: tr("Chat"), icon: "chat", group: 0, primary: true, match: (p) => p === "/" || p === "" },
  { href: "/oracle/", label: tr("Oracle"), icon: "oracle", group: 0, match: (p) => p.startsWith("/oracle") },
  // Une session liée à un dépôt GitHub, dans un dossier jetable.
  { href: "/code/", label: tr("Code"), icon: "code", group: 0, primary: true, match: (p) => p.startsWith("/code") },
  // Projets (avec leurs espaces partagés) ; les salons ont leur propre entrée (un salon peut suivre l'espace d'un projet).
  { href: "/projects/", label: tr("Projets"), icon: "folder", group: 0, primary: true, match: (p) => p.startsWith("/projects") || p.startsWith("/workspaces") },
  { href: "/rooms/", label: tr("Salons"), icon: "rooms", group: 0, match: (p) => p.startsWith("/rooms") },
  { href: "/artifacts/", label: tr("Artefacts"), icon: "artifact", group: 0, match: (p) => p.startsWith("/artifacts") },
  { href: "/kanban/", label: tr("Tâches"), icon: "kanban", group: 1, primary: true, match: (p) => p.startsWith("/kanban") },
  { href: "/cron/", label: tr("Récurrentes"), icon: "clock", group: 1, match: (p) => p.startsWith("/cron") },
  { href: "/memory/", label: tr("Mémoire"), icon: "brain", group: 2, match: (p) => p.startsWith("/memory") },
  { href: "/files/", label: tr("Fichiers"), icon: "file", group: 2, match: (p) => p.startsWith("/files") },
  { href: "/settings/", label: tr("Réglages"), icon: "gear", group: 2, match: (p) => p.startsWith("/settings") },
  { href: "/aide/", label: tr("Aide"), icon: "help", group: 2, match: (p) => p.startsWith("/aide") },
];

/** Destinations de la palette qui n'ont pas d'entrée propre dans le rail. */
const EXTRA_LINKS: Array<{ href: string; label: string; icon: IconName }> = [{ href: "/office/", label: tr("Le bureau"), icon: "screen" }];

const KEY = "neo.rail.collapsed";

/** Pastille de santé du serveur (docteur + mémoire) : rien si le compte n'a pas accès au docteur. */
function Health() {
  const [h, setH] = useState<{ level: "ok" | "warn" | "bad"; text: string } | null>(null);
  useEffect(() => {
    let live = true;
    const load = () => {
      if (document.hidden) return;
      void Promise.all([doctorChecks(), stats().catch(() => null)]).then(
        ([d, s]) => live && setH(healthSummary(d, s)),
        () => live && setH(null),
      );
    };
    load();
    const t = setInterval(load, 300_000);
    return () => {
      live = false;
      clearInterval(t);
    };
  }, []);
  if (!h) return null;
  const short = h.level === "bad" ? tr("en échec") : tr("à voir");
  return (
    <Link href="/settings/?tab=system" data-tour="health" className={`health ${h.level}`} title={h.text} aria-label={h.level === "ok" ? tr("Santé : {0}", h.text) : `${short}${colon()}${h.text}`}>
      {h.level === "ok" ? <span className="dot" /> : <><Icon name="alert" size={14} />{short}</>}
    </Link>
  );
}

function Status({ collapsed }: { collapsed: boolean }) {
  const st = useConvState();
  const label = st.conn === "open" ? tr("connecté") : st.conn === "connecting" ? tr("connexion…") : tr("hors ligne");
  return (
    <span className={`conn ${st.conn}`} title={st.connDetail ?? label}>
      <span className="dot" />
      {!collapsed && <span>{label}</span>}
      <span className="sr-only">{collapsed ? label : ""}</span>
      {!collapsed && <Health />}
    </span>
  );
}

/**
 * État de la connexion : à la perte, la mascotte dort, un compte à rebours dit quand la prochaine tentative part et
 * « Réessayer » la lance tout de suite ; au retour, un « Reconnecté » discret. Le brouillon n'est jamais perdu.
 */
function Banner() {
  const conv = useConv();
  const st = useConvState();
  const [now, setNow] = useState(() => Date.now());
  const [back, setBack] = useState(false);
  const wasDown = useRef(false);
  const copies = useOfflineSince();
  const everOpen = useRef(false);

  useEffect(() => {
    if (st.conn === "open") return;
    const t = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(t);
  }, [st.conn]);

  useEffect(() => {
    if (st.conn !== "open") {
      // « Reconnecté » n'a de sens qu'après une vraie coupure, pas à la première connexion.
      wasDown.current = everOpen.current;
      setBack(false);
      return;
    }
    everOpen.current = true;
    if (!wasDown.current) return;
    wasDown.current = false;
    setBack(true);
    const t = setTimeout(() => setBack(false), 2500);
    return () => clearTimeout(t);
  }, [st.conn]);

  if (st.conn === "open") {
    return back ? (
      <div className="banner ok" role="status">
        <Icon name="check" size={16} />
        <span>{tr("Reconnecté.")}</span>
      </div>
    ) : null;
  }
  // Refus d'identité : inutile de réessayer, on garde le message du serveur tel quel.
  if (isRefused(st)) {
    return (
      <div className="banner error" role="alert">
        <Mascot state="error" width={36} className="banner-mascot" />
        <span>{st.connDetail}</span>
      </div>
    );
  }
  const left = secondsLeft(st.retryAt, now);
  return (
    <div className="banner error" role="alert">
      {st.conn === "closed" ? <Mascot state="sleeping" width={44} className="banner-mascot" /> : <span className="spinner" aria-hidden="true" />}
      <span>
        {st.conn === "closed" ? `${friendlyDetail(st.connDetail)} ` : ""}
        {reconnectLabel(st.conn, left)}{" "}{tr("Votre brouillon est conservé.")}
      </span>
      {st.conn === "closed" && (
        <button type="button" className="btn" onClick={() => conv.retryNow()}>
          {tr("Réessayer")}
        </button>
      )}
      {st.conn === "closed" && copies !== null && (
        <a className="btn ghost" href={OFFLINE_PAGE}>
          {tr("Lire hors connexion")}
        </a>
      )}
    </div>
  );
}

const THEMES: Array<{ id: Theme; label: string; icon: IconName }> = [
  { id: "dark", label: tr("Thème sombre"), icon: "moon" },
  { id: "light", label: tr("Thème clair"), icon: "sun" },
  { id: "auto", label: tr("Thème du système"), icon: "auto" },
];

/** Sombre → clair → système ; le choix est mémorisé et appliqué tout de suite. */
function ThemeToggle() {
  const [theme, setTheme] = useState<Theme>("dark");
  useEffect(() => {
    setTheme(currentTheme());
    // La palette de commandes change aussi le thème.
    const sync = () => setTheme(currentTheme());
    window.addEventListener(THEME_EVENT, sync);
    return () => window.removeEventListener(THEME_EVENT, sync);
  }, []);
  const next = THEMES[(THEMES.findIndex((t) => t.id === theme) + 1) % THEMES.length] ?? THEMES[0]!;
  const cur = THEMES.find((t) => t.id === theme) ?? THEMES[0]!;
  return (
    <button
      type="button"
      className="theme-toggle"
      title={tr("{0} — passer à : {1}", cur.label, next.label.toLowerCase())}
      aria-label={tr("{0}. Passer à : {1}", cur.label, next.label.toLowerCase())}
      onClick={() => {
        applyTheme(next.id);
      }}
    >
      <Icon name={cur.icon} size={17} />
    </button>
  );
}

/** Sur téléphone la barre du bas montre les modes `primary` ; les autres sont sous « Plus ».
 * Les modes sans ceux que le serveur ferme à cette personne (#166) n'y sont pas. Avant sa réponse : tous. */
function useOpenModes(): Mode[] {
  const [closed, setClosed] = useState<string[]>([]);
  useEffect(() => {
    let live = true;
    void serverInterface().then((v) => live && setClosed(v?.closed ?? []));
    return () => {
      live = false;
    };
  }, []);
  return useMemo(() => MODES.filter((m) => !closed.some((page) => m.href === `/${page}/`)), [closed]);
}

function Rail() {
  const path = usePathname() ?? "/";
  const [more, setMore] = useState(false);
  useEffect(() => setMore(false), [path]);
  useEffect(() => {
    if (!more) return;
    const esc = (e: KeyboardEvent) => e.key === "Escape" && setMore(false);
    document.addEventListener("keydown", esc);
    return () => document.removeEventListener("keydown", esc);
  }, [more]);
  const [collapsed, setCollapsed] = useState(false);
  const modes = useOpenModes();
  const activeIdx = modes.findIndex((m) => m.match(path));
  const list = useRef<HTMLUListElement>(null);
  // Fenêtre basse : la liste défile ; l'écran ouvert y reste visible.
  useEffect(() => {
    const ul = list.current;
    const el = ul?.querySelector<HTMLElement>("[aria-current=page]");
    if (!ul || !el || ul.scrollHeight <= ul.clientHeight) return;
    const u = ul.getBoundingClientRect();
    const r = el.getBoundingClientRect();
    if (r.top < u.top) ul.scrollTop += r.top - u.top - 8;
    else if (r.bottom > u.bottom) ul.scrollTop += r.bottom - u.bottom + 24;
  }, [activeIdx, collapsed]);
  const active = activeIdx >= 0 ? modes[activeIdx] : undefined;
  // Position de la pastille qui glisse : rang du mode, plus la hauteur des titres de section placés avant lui.
  const activeGap = active ? modes.slice(0, activeIdx + 1).filter((m, i) => m.group >= 0 && (i === 0 || modes[i - 1]!.group !== m.group)).length : 0;
  const st = useConvState();
  // L'état de l'agent se voit depuis n'importe quel mode : un tour en cours, ou une carte qui attend une réponse.
  const sessions = useLive();
  const waits = waitingElsewhere(sessions, st.storedId);
  // La demande d'un membre de salon se compte sur « Salons », là où l'on y répond.
  const nRooms = waits.filter((s) => s.room).length;
  const nCards = st.cards.length + waits.length - nRooms;
  // La session ouverte se signale sur l'écran qui la montre.
  const home = st.code ? "/code/" : "/";
  const live = nCards > 0 ? "attn" : st.running || sessions.length > 0 ? "busy" : "";
  // Le journal du tableau de bord : une pastille tant que des événements n'ont pas été vus (échec ou terminé).
  const [unseen, setUnseen] = useState(0);
  useEffect(() => {
    const poll = () => !document.hidden && void listFeed(1).then((f) => setUnseen(f.unseen)).catch(() => undefined);
    poll();
    const t = setInterval(poll, 30000);
    window.addEventListener(FEED_SEEN_EVENT, poll);
    return () => {
      clearInterval(t);
      window.removeEventListener(FEED_SEEN_EVENT, poll);
    };
  }, [path]);
  // Les résultats de tâches planifiées que personne n'a lus.
  const [unread, setUnread] = useState(0);
  useEffect(() => {
    const poll = () => !document.hidden && void cronInbox().then((b) => setUnread(b.unread)).catch(() => undefined);
    poll();
    const t = setInterval(poll, 30000);
    window.addEventListener(INBOX_SEEN_EVENT, poll);
    return () => {
      clearInterval(t);
      window.removeEventListener(INBOX_SEEN_EVENT, poll);
    };
  }, [path]);
  const unreadText = unread > 0 ? trn(unread, "{0} résultat non lu", "{0} résultats non lus") : "";
  const unseenText = unseen > 0 ? trn(unseen, "{0} nouvelle entrée dans le journal du Dashboard", "{0} nouvelles entrées dans le journal du Dashboard") : "";
  // Infobulle d'une entrée du menu : ce que dit la pastille (et le nom, quand le menu est replié).
  const tip = (href: string, label: string) => {
    const why = href === "/today/" ? unseenText : href === "/cron/" ? unreadText : href === "/rooms/" ? (nRooms > 0 ? trn(nRooms, "{0} agent attend votre accord", "{0} agents attendent votre accord") : "") : href === "/" ? liveText.trim().replace(/^\(|\)$/g, "") : "";
    return why ? (collapsed ? `${label} — ${why}` : why) : collapsed ? label : "";
  };
  const liveText = live === "attn" ? tr(" (une demande attend votre réponse)") : live === "busy" ? tr(" (un tour est en cours)") : "";

  // Réglage mémorisé ; sans choix, déplié (icône et texte : on lit où l'on va) sauf sur un écran étroit, où l'on garde la place.
  useEffect(() => {
    try {
      const saved = localStorage.getItem(KEY);
      setCollapsed(saved === null ? window.innerWidth < 1100 : saved === "1");
    } catch {
      /* stockage indisponible : on garde l'état par défaut */
    }
  }, []);

  const toggle = () => {
    setCollapsed((c) => {
      try {
        localStorage.setItem(KEY, c ? "0" : "1");
      } catch {
        /* sans mémoire, le réglage vaut pour cet onglet */
      }
      return !c;
    });
  };

  return (
    <nav className={`rail${collapsed ? " collapsed" : ""}`} aria-label={tr("Modes")}>
      <div className="rail-head">
        <Link href="/" className={`brand${live ? ` ${live}` : ""}`} aria-label={tr("Neo, accueil{0}", liveText)} title={liveText ? tr("Neo{0}", liveText) : undefined}>
          <span className="brand-mark">
            <Mark size={collapsed ? 22 : 20} />
            {live && <span className="brand-dot" aria-hidden="true" />}
          </span>
          {!collapsed && <span className="wordmark">neo</span>}
        </Link>
        <button
          type="button"
          className="rail-toggle"
          onClick={toggle}
          aria-expanded={!collapsed}
          aria-label={collapsed ? tr("Déplier le menu") : tr("Replier le menu")}
          title={collapsed ? tr("Déplier le menu") : tr("Replier le menu")}
        >
          <Icon name="panel" size={18} />
        </button>
      </div>
      <ul
        ref={list}
        className="rail-list"
        style={{
          ["--idx" as string]: Math.max(0, activeIdx),
          ["--gap" as string]: activeGap,
          ["--n" as string]: modes.length,
        }}
        data-active={activeIdx >= 0}
      >
        {modes.map((m, i) => {
          const on = m.match(path);
          // Menu déplié : au bout de la ligne, pour ne pas couvrir l'icône. Replié ou sur téléphone : sur l'icône.
          const marks = (
            <>
              {m.href === "/rooms/" && nRooms > 0 && <span className="nav-badge attn" aria-hidden="true">{badge(nRooms)}</span>}
              {m.href === home && live === "attn" && <span className="nav-badge attn" aria-hidden="true">{badge(nCards)}</span>}
              {m.href === home && live === "busy" && <span className="nav-dot busy" aria-hidden="true" />}
              {m.href === "/today/" && unseen > 0 && <span className="nav-badge" aria-hidden="true">{badge(unseen)}</span>}
              {m.href === "/cron/" && unread > 0 && <span className="nav-badge" aria-hidden="true">{badge(unread)}</span>}
            </>
          );
          return (
            <Fragment key={m.href}>
            {m.group >= 0 && (i === 0 || modes[i - 1]!.group !== m.group) && (
              <li className={`rail-group${m.primary ? "" : " rail-sec"}`} aria-hidden="true">
                {GROUPS[m.group]}
              </li>
            )}
            <li className={m.primary ? undefined : "rail-sec"}>
              <Link
                href={m.href}
                data-tour={m.icon === "oracle" ? "oracle" : undefined}
                className={`rail-item${on ? " active" : ""}`}
                aria-current={on ? "page" : undefined}
                title={tip(m.href, m.label) || undefined}
              >
                <span className="rail-ico">
                  <Icon name={m.icon} />
                  {collapsed && marks}
                </span>
                {/* Le nom accessible est le texte visible, suivi de ce que dit la pastille (WCAG 2.5.3 : le nom contient le libellé). */}
                {collapsed ? <span className="sr-only">{m.label}</span> : <span className="rail-label">{m.label}</span>}
                {!collapsed && marks}
                <span className="rail-mlabel" aria-hidden="true">
                  {m.label}
                </span>
                {(() => {
                  const extra = m.href === home ? liveText.trim().replace(/^\(|\)$/g, "") : m.href === "/today/" ? unseenText : m.href === "/cron/" ? unreadText : "";
                  return extra ? <span className="sr-only">{` (${extra})`}</span> : null;
                })()}
              </Link>
            </li>
            </Fragment>
          );
        })}
        <li className="rail-morewrap">
          <button
            type="button"
            className={`rail-item rail-more${(active && !active.primary) || more ? " active" : ""}`}
            aria-haspopup="dialog"
            aria-expanded={more}
            onClick={() => setMore((o) => !o)}
          >
            <span className="sr-only">{unread > 0 ? `${tr("Plus de modes")} (${unreadText})` : tr("Plus de modes")}</span>
            <span className="rail-ico">
              <Icon name="more" />
              {unread > 0 && <span className="nav-badge" aria-hidden="true">{badge(unread)}</span>}
            </span>
            <span className="rail-mlabel" aria-hidden="true">
              {tr("Plus")}
            </span>
          </button>
        </li>
      </ul>
      {more && (
        <>
          <button type="button" className="more-scrim" aria-label={tr("Fermer")} onClick={() => setMore(false)} />
          <div className="more-sheet" role="dialog" aria-label={tr("Autres modes")}>
            <div className="more-grid">
              {modes.filter((m) => !m.primary).map((m) => (
                <Link key={m.href} href={m.href} className={`more-item${m.match(path) ? " active" : ""}`} aria-current={m.match(path) ? "page" : undefined}>
                  <Icon name={m.icon} size={22} />
                  <span>{m.href === "/cron/" && unread > 0 ? `${m.label} (${badge(unread)})` : m.label}</span>
                </Link>
              ))}
              <button
                type="button"
                className="more-item"
                onClick={() => {
                  setMore(false);
                  window.dispatchEvent(new Event(PALETTE_EVENT));
                }}
              >
                <Icon name="search" size={22} />
                <span>{tr("Rechercher")}</span>
              </button>
            </div>
            <div className="more-foot">
              <Status collapsed={false} />
              <ThemeToggle />
            </div>
          </div>
        </>
      )}
      {!collapsed && (
        <button type="button" className="rail-search" data-tour="search" onClick={() => window.dispatchEvent(new Event(PALETTE_EVENT))}>
          <Icon name="search" size={15} />
          <span>{tr("Rechercher")}</span>
          <kbd suppressHydrationWarning>{paletteKey()}</kbd>
        </button>
      )}
      {!collapsed && <ModStatusLine />}
      <div className="rail-foot">
        <Status collapsed={collapsed} />
        <button
          type="button"
          className={`theme-toggle${collapsed ? "" : " rail-foot-search"}`}
          title={tr("Palette de commandes ({0})", paletteKey())}
          suppressHydrationWarning
          aria-label={tr("Palette de commandes")}
          onClick={() => window.dispatchEvent(new Event(PALETTE_EVENT))}
        >
          <Icon name="search" size={17} />
        </button>
        <ThemeToggle />
      </div>
    </nav>
  );
}

function Attention() {
  const st = useConvState();
  useAttention(st, useLive(), useOpenSession());
  useConversationUrl();
  useOfflineSync(st.conn === "open", st.running);
  // Un tour qui commence ou finit ici, une carte à laquelle on répond : l'état des conversations est relu tout de suite.
  useEffect(() => refreshLive(), [st.running, st.cards.length, st.storedId]);
  return null;
}

/**
 * Une conversation qu'on ne regarde pas attend un accord ou une réponse : on le dit sur toutes les pages, avec le chemin
 * pour y aller (sans réponse, le serveur refuse la demande au bout de quelques minutes).
 */
function WaitingElsewhere() {
  const st = useConvState();
  const live = useLive();
  const path = usePathname() ?? "/";
  const open = useOpenSession();
  const [later, setLater] = useState<string[]>([]);
  // Sur les autres pages, la conversation ouverte dans le chat n'est pas sous les yeux non plus.
  const watched = useWatched();
  const all = waitingElsewhere(live, path === "/" || path.startsWith("/code") ? st.storedId : null).filter((s) => !watched.includes(s.id) && !onItsPage(s, path, typeof window === "undefined" ? "" : window.location.search));
  const key = all.map((s) => s.id).join(" ");
  // « Plus tard » vaut pour cette demande : la suivante de la même conversation s'affichera de nouveau.
  useEffect(() => setLater((l) => l.filter((id) => key.split(" ").includes(id))), [key]);
  const shown = all.filter((s) => !later.includes(s.id));
  const first = shown[0];
  if (!first) return null;
  return (
    <div className="banner ask" role="status">
      <Icon name="shield" size={16} />
      <span>
        {waitingText(first)}
        {shown.length > 1 && ` ${trn(shown.length - 1, "(et {0} autre)", "(et {0} autres)")}`}
      </span>
      <button type="button" className="btn primary" onClick={() => open(first)}>
        {tr("Répondre")}
      </button>
      <button type="button" className="btn ghost" onClick={() => setLater((l) => [...l, first.id])}>
        {tr("Plus tard")}
      </button>
    </div>
  );
}

/** Le nombre d'une pastille : au plus « 99+ ». */
const badge = (n: number) => (n > 99 ? "99+" : String(n));

/** La palette propose les mêmes modes que le menu. */
function Palette() {
  const modes = useOpenModes();
  const links = useMemo(() => [...modes, ...EXTRA_LINKS], [modes]);
  return <CommandPalette modes={links} />;
}

export function Shell({ children }: { children: ReactNode }) {
  const path = usePathname() ?? "/";
  // La page d'un lien partagé se lit sans compte, celle des copies de l'appareil sans réseau : ni menu, ni connexion au serveur.
  if (path.startsWith("/share") || path.startsWith("/interview") || path.startsWith("/offline")) return <>{children}</>;
  return (
    <ConversationProvider>
      <Attention />
      <Palette />
      <ShortcutsSheet />
      <DialogHost />
      <Welcome />
      <UnpushedHost />
      <div className="shell">
        <Rail />
        <TourSpot />
        <ModsHost />
        <div className="content">
          <Banner />
          <MaintenanceBanner />
          <WaitingElsewhere />
          <main className="main" key={path}>
            {children}
          </main>
        </div>
        <ModDock />
      </div>
    </ConversationProvider>
  );
}
