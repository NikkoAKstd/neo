"use client";

import { agentName } from "@/lib/agentName";
import { FAN_NAME } from "@/lib/fanOut";
import { tr } from "@/lib/i18n";
import { useRouter } from "next/navigation";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Icon, type IconName } from "./Icon";
import { EFFORT_STEPS, effortLabel, formatCost, formatTokens, modelName, turnCost } from "@/lib/models";
import { modelOptions, type ModelDetail } from "@/lib/settings";
import { announceNav } from "@/lib/urlSelection";
import { mayLeave } from "@/lib/useUnsaved";
import { errorText } from "@/lib/rpc";
import { withFound, type Entry } from "@/lib/palette";
import { documentHits, hits, MIN_LETTERS, NOTHING, searchAll, searchDocuments, type Found, type FoundDocument, type Hit } from "@/lib/search";
import { isPdf, openPdf } from "@/lib/documents";
import { ago, findTerm, listSessions, sessionLabel, snippetParts } from "@/lib/sessions";
import type { SessionRow } from "@/lib/conversation";
import { applyTheme, currentTheme, type Theme } from "@/lib/theme";
import { SHORTCUTS_EVENT } from "./ShortcutsSheet";
import { useProfiles } from "@/lib/useProfiles";
import { COLUMNS, applyColumn, applyReading, currentColumn, currentReading } from "@/lib/layout";
import { REASONINGS, applyReasoning, reasoningPref } from "@/lib/reasoning";
import { DENSITIES, applyDensity, currentDensity } from "@/lib/density";
import { useConv, useConvState } from "@/lib/useConversation";
import { projectTree, type Project } from "@/lib/projects";
import { listRooms, type Room } from "@/lib/rooms";
import { listWorkspaces, type SharedWorkspace } from "@/lib/workspaces";
import { listArtifacts, listFolders, kindLabel, type Artifact, type ArtifactFolder } from "@/lib/artifacts";
import { mcpServers, type McpServer } from "@/lib/settings";
import { SETTINGS_TABS } from "@/lib/settingsTabs";

/** Les boutons de l'interface ouvrent la palette par cet événement. */
export const PALETTE_EVENT = "neo:palette";
/** La palette demande à la conversation d'ouvrir le volet des fichiers. */
export const FILES_EVENT = "neo:files";
/** La palette demande à la conversation d'ouvrir sa recherche. */
export const FIND_EVENT = "neo:find";

type ModeLink = { href: string; label: string; icon: IconName };
type Item = Entry & { icon: IconName; run: () => void | Promise<void>; /** Le texte secondaire s'affiche à droite (conversations, artefacts, modèles). */ showHint?: boolean; /** Où sont les mots cherchés (`>>>mot<<<`). */ snippet?: string };

const THEME_ORDER: Theme[] = ["dark", "light", "auto"];
const THEME_NAMES: Record<Theme, string> = { dark: tr("sombre"), light: tr("clair"), auto: tr("du système") };

/**
 * Palette de commandes (Ctrl/⌘ + K) : aller à un mode, ouvrir ou reprendre une conversation, régler l'effort,
 * changer de thème, sans lâcher le clavier. La liste des conversations se charge à l'ouverture.
 */
/** Les entrées qui quittent la page ouverte (les autres agissent sur place). */
const LEAVES = /^(?:new$|find$|(?:go|profile|p|w|r|a|af|set|mcp|s|t|m):)/;

export function CommandPalette({ modes }: { modes: ModeLink[] }) {
  const router = useRouter();
  const conv = useConv();
  const st = useConvState();
  const [open, setOpen] = useState(false);
  const [q, setQ] = useState("");
  const [at, setAt] = useState(0);
  const [sessions, setSessions] = useState<SessionRow[]>([]);
  const [models, setModels] = useState<ModelDetail[]>([]);
  const [projects, setProjects] = useState<Project[]>([]);
  const [spaces, setSpaces] = useState<SharedWorkspace[]>([]);
  const [rooms, setRooms] = useState<Room[]>([]);
  const [artifacts, setArtifacts] = useState<Artifact[]>([]);
  const [found, setFound] = useState<Found>(NOTHING);
  const [docs, setDocs] = useState<FoundDocument[]>([]);
  /** Ce qui cherche encore : le serveur, puis les documents (plus lents). */
  const [busy, setBusy] = useState<"" | "all" | "docs">("");
  const [folders, setFolders] = useState<ArtifactFolder[]>([]);
  const [mcp, setMcp] = useState<McpServer[]>([]);
  const profileList = useProfiles(st.conn === "open" && open);
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const back = useRef<HTMLElement | null>(null);

  const close = useCallback(() => {
    setOpen(false);
    setQ("");
    back.current?.focus?.();
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setOpen((o) => {
          if (!o) back.current = document.activeElement as HTMLElement | null;
          return !o;
        });
      }
    };
    const onOpen = () => {
      back.current = document.activeElement as HTMLElement | null;
      setOpen(true);
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener(PALETTE_EVENT, onOpen);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener(PALETTE_EVENT, onOpen);
    };
  }, []);

  useEffect(() => {
    if (!open) return;
    setQ("");
    setAt(0);
    input.current?.focus();
    if (st.conn === "open") {
      listSessions({ limit: 40 }).then(setSessions).catch(() => undefined);
      projectTree(st.profile || undefined).then((l) => setProjects(l.filter((p) => !p.isNoProject))).catch(() => undefined);
      listWorkspaces(st.profile || "default").then(setSpaces).catch(() => undefined);
      listRooms().then(setRooms).catch(() => undefined);
      listArtifacts({ limit: 100 }).then(setArtifacts).catch(() => undefined);
      listFolders().then(setFolders).catch(() => undefined);
      mcpServers().then(setMcp).catch(() => undefined);
      modelOptions(st.profile)
        .then((r) => setModels(r.providers.flatMap((p) => p.model_details ?? [])))
        .catch(() => undefined);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  // Le serveur cherche dans tout ce que la personne a ici ; les documents, à lire en entier, attendent qu'elle ait fini d'écrire.
  const words = q.trim();
  useEffect(() => {
    setDocs([]);
    if (!open || st.conn !== "open" || words.length < MIN_LETTERS) {
      setFound(NOTHING);
      return setBusy("");
    }
    const stop = new AbortController();
    const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
    setBusy("all");
    void (async () => {
      await wait(200);
      if (stop.signal.aborted) return;
      const f = await searchAll(words, stop.signal).catch(() => NOTHING);
      if (stop.signal.aborted) return;
      setFound(f);
      setBusy("docs");
      await wait(500);
      if (stop.signal.aborted) return;
      const d = await searchDocuments(words, st.profile || "default", stop.signal).catch(() => ({ documents: [] }));
      if (stop.signal.aborted) return;
      setDocs(d.documents);
      setBusy("");
    })();
    return () => stop.abort();
  }, [words, open, st.conn, st.profile]);

  const items = useMemo<Item[]>(() => {
    const go = (href: string) => () => (router.push(href), announceNav(href));
    const out: Item[] = [
      {
        id: "new",
        label: tr("Nouvelle conversation"),
        group: tr("Actions"),
        icon: "plus",
        run: () => {
          router.push("/");
          conv.startDraft({ profile: st.profile });
        },
      },
      ...modes.map<Item>((m) => ({ id: `go:${m.href}`, label: m.label, hint: tr("aller à"), group: tr("Aller à"), icon: m.icon, run: go(m.href) })),
    ];
    if (st.liveId) {
      for (const lvl of ["", ...EFFORT_STEPS]) {
        out.push({
          id: `effort:${lvl || "auto"}`,
          label: tr("Effort : {0}", (lvl ? effortLabel(lvl) : tr("Automatique")).toLowerCase()),
          hint: "raisonnement",
          group: tr("Conversation"),
          icon: "auto",
          run: () => void conv.call("config.set", { key: "reasoning_effort", value: lvl }).catch(() => undefined),
        });
      }
    }
    if (st.liveId) {
      const set = (key: string, value: string) => () => void conv.call("config.set", { key, value }).catch(() => undefined);
      for (const [v, label] of [["manual", tr("demander (une carte par action à risque)")], ["smart", tr("équilibrée (seul le risqué demande)")], ["off", tr("libre (aucune carte)")]] as const) {
        if (st.approvalMode !== v) out.push({ id: `mode:${v}`, label: tr("Autonomie : {0}", label), hint: tr("approbation permissions plan build auto"), group: tr("Conversation"), icon: "shield", run: set("approval_mode", v) });
      }
      out.push({ id: "fast", label: st.fast ? tr("Vitesse normale") : tr("Vitesse rapide"), hint: tr("fast priorité"), group: tr("Conversation"), icon: "auto", run: set("fast", st.fast ? "normal" : "fast") });
      out.push({ id: "fan", label: st.fanOut ? tr("Quitter le mode {0}", FAN_NAME) : tr("Passer en mode {0}", FAN_NAME), hint: tr("sous-agents parallèle décomposer"), group: tr("Conversation"), icon: "matrix", run: set("fan_out", st.fanOut ? "off" : "on") });
      out.push({ id: "yolo", label: st.yolo ? tr("Redemander les accords") : tr("Ne plus demander d'accord (cette conversation)"), hint: "approbations", group: tr("Conversation"), icon: "shield", run: () => void conv.setYolo(!st.yolo).catch(() => undefined) });
      out.push({ id: "compress", label: tr("Compresser l'historique"), hint: "contexte", group: tr("Conversation"), icon: "archive", run: () => void conv.compress().then((m) => conv.note(tr("compression : {0}", m))).catch(() => undefined) });
      if (st.items.length > 0) out.push({ id: "find", label: tr("Rechercher dans la conversation"), hint: tr("chercher texte"), group: tr("Conversation"), icon: "search", run: () => void (router.push("/"), setTimeout(() => window.dispatchEvent(new Event(FIND_EVENT)), 50)) });
      if (st.storedId) out.push({ id: "files", label: tr("Ouvrir les fichiers de l'espace de travail"), hint: "volet", group: tr("Conversation"), icon: "folderOpen", run: () => void window.dispatchEvent(new Event(FILES_EVENT)) });
      for (const d of models) {
        if (d.id === st.model || d.alias === st.model) continue;
        const cost = turnCost(d.price_input, d.price_output);
        out.push({
          id: `model:${d.alias}`,
          label: tr("Modèle : {0}", modelName(d)),
          hint: [formatTokens(d.context_window), cost != null ? `${formatCost(cost)} / tour` : ""].filter(Boolean).join(" · "),
          showHint: true,
          group: tr("Modèle"),
          icon: "brain",
          run: () => void conv.setModel(d.id).catch(() => undefined),
        });
      }
    }
    const cur = currentTheme();
    for (const t of THEME_ORDER) {
      if (t !== cur) out.push({ id: `theme:${t}`, label: tr("Thème {0}", THEME_NAMES[t]), hint: tr("apparence"), group: tr("Apparence"), icon: t === "light" ? "sun" : t === "dark" ? "moon" : "auto", run: () => applyTheme(t) });
    }
    if (profileList.length > 1) {
      for (const p of profileList) {
        if (p.name === (st.profile ?? "default")) continue;
        out.push({ id: `profile:${p.name}`, label: tr("Nouvelle conversation dans l'agent {0}", agentName(p.name, p.display_name)), hint: tr("bot agent"), group: tr("Actions"), icon: "user", run: () => (router.push("/"), conv.startDraft({ profile: p.name })) });
      }
    }
    out.push({ id: "shortcuts", label: tr("Raccourcis clavier"), hint: tr("aide touches ?"), group: tr("Actions"), icon: "menu", run: () => void setTimeout(() => window.dispatchEvent(new Event(SHORTCUTS_EVENT)), 30) });
    out.push({ id: "reading", label: currentReading() ? tr("Quitter le mode lecture") : tr("Mode lecture"), hint: tr("plein écran masquer"), group: tr("Apparence"), icon: "expand", run: () => applyReading(!currentReading()) });
    for (const c of COLUMNS) {
      if (c.id !== currentColumn()) out.push({ id: `col:${c.id}`, label: tr("Largeur du texte : {0}", c.label.toLowerCase()), hint: tr("colonne apparence"), group: tr("Apparence"), icon: "menu", run: () => applyColumn(c.id) });
    }
    for (const r of REASONINGS) {
      if (r.id !== reasoningPref()) out.push({ id: `reasoning:${r.id}`, label: tr("Raisonnement du modèle : {0}", r.label.toLowerCase()), hint: tr("apparence réflexion"), group: tr("Apparence"), icon: "brain", run: () => applyReasoning(r.id) });
    }
    const dens = currentDensity();
    for (const d of DENSITIES) {
      if (d.id !== dens) out.push({ id: `density:${d.id}`, label: tr("Densité {0}", d.label.toLowerCase()), hint: tr("apparence espacement"), group: tr("Apparence"), icon: "menu", run: () => applyDensity(d.id) });
    }
    for (const p of projects) out.push({ id: `p:${p.id}`, label: tr("Projet : {0}", p.name), hint: tr("ouvrir dossier"), group: tr("Projets et salons"), icon: "folder", run: go(`/projects/?id=${encodeURIComponent(p.id)}`) });
    for (const w of spaces) out.push({ id: `w:${w.name}`, label: tr("Espace partagé : {0}", w.name), hint: tr("ouvrir membres"), group: tr("Projets et salons"), icon: "folderOpen", run: go(`/projects/?id=${encodeURIComponent(`ws:${w.name}`)}`) });
    for (const r of rooms) out.push({ id: `r:${r.room_id}`, label: tr("Salon : {0}", r.name), hint: tr("ouvrir discussion"), group: tr("Projets et salons"), icon: "rooms", run: go(`/rooms/?id=${encodeURIComponent(r.room_id)}`) });
    for (const a of artifacts) {
      out.push({ id: `a:${a.id}`, label: a.title, hint: `${kindLabel(a.kind)} · ${ago(a.updated_at)}`, showHint: true, group: tr("Artefacts"), icon: "artifact", run: go(`/artifacts/?id=${encodeURIComponent(a.id)}`) });
    }
    for (const f of folders) out.push({ id: `af:${f.id}`, label: tr("Dossier d'artefacts : {0}", f.name), hint: tr("ouvrir artefacts"), group: tr("Artefacts"), icon: "folder", run: go(`/artifacts/?folder=${encodeURIComponent(f.id)}`) });
    for (const t of SETTINGS_TABS) out.push({ id: `set:${t.id}`, label: tr("Réglages : {0}", t.label), hint: tr("paramètres configuration"), group: tr("Réglages"), icon: "gear", run: go(`/settings/?tab=${t.id}`) });
    for (const m of mcp) out.push({ id: `mcp:${m.name}`, label: tr("Serveur MCP : {0}", m.name), hint: tr("connecteur outils"), group: tr("Réglages"), icon: "gear", run: go("/settings/?tab=mcp") });
    for (const s of sessions) {
      out.push({
        id: `s:${s.id}`,
        label: sessionLabel(s),
        hint: ago(s.last_active),
        showHint: true,
        group: tr("Conversations"),
        icon: "chat",
        run: () => {
          router.push("/");
          void conv.resume(s.id, sessionLabel(s)).catch((e) => conv.note(errorText(e), "error"));
        },
      });
    }
    return out;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [modes, sessions, models, st.liveId, st.storedId, st.profile, st.model, st.fast, st.yolo, st.approvalMode, st.items.length, profileList, projects, spaces, rooms, artifacts, folders, mcp, open]);

  const results = useMemo<Item[]>(() => {
    const conversation = (h: Hit) => () => {
      router.push("/");
      // La conversation s'ouvre sur le passage trouvé, pas à la fin.
      const ready = (ok: boolean) => ok && setTimeout(() => window.dispatchEvent(new CustomEvent(FIND_EVENT, { detail: findTerm(words, h.snippet) })), 50);
      void conv.resume(h.id.slice(2), h.label).then(ready, (e) => conv.note(errorText(e), "error"));
    };
    const page = (href: string) => () => (router.push(href), announceNav(href));
    const pdf = (d: FoundDocument) => () => void openPdf(`/project/${d.project_id}/${d.path}`, d.page ?? undefined).catch((e) => conv.note(errorText(e), "error"));
    return [
      ...hits(found).map((h) => ({ ...h, showHint: true, run: h.href ? page(h.href) : conversation(h) })),
      ...documentHits(docs).map((h, i) => ({ ...h, showHint: true, run: isPdf(docs[i]!.path) ? pdf(docs[i]!) : page(h.href!) })),
    ];
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [found, docs]);

  const shown = useMemo(() => withFound(items, results, q), [items, results, q]);
  useEffect(() => setAt(0), [q]);
  useEffect(() => {
    list.current?.querySelector<HTMLElement>('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [at, shown]);

  if (!open) return null;

  const pick = async (it: Item | undefined) => {
    if (!it) return;
    setOpen(false);
    setQ("");
    // Ce qui change de page passe par la même question que les liens du menu.
    if (LEAVES.test(it.id) && !(await mayLeave())) return;
    void it.run();
  };
  const onKey = (e: React.KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      close();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      setAt((i) => Math.min(shown.length - 1, i + 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setAt((i) => Math.max(0, i - 1));
    } else if (e.key === "Home" && e.ctrlKey) {
      setAt(0);
    } else if (e.key === "Enter" && !e.nativeEvent.isComposing) {
      e.preventDefault();
      void pick(shown[at]);
    } else if (e.key === "Tab") {
      e.preventDefault();
    }
  };

  let lastGroup = "";
  return createPortal(
    <div
      className="pal-back"
      onPointerDown={(e) => {
        if (e.target === e.currentTarget) close();
      }}
    >
      <div className="pal" role="dialog" aria-modal="true" aria-label={tr("Palette de commandes")} onKeyDown={onKey}>
        <div className="pal-field">
          <Icon name="search" size={17} />
          <input
            ref={input}
            value={q}
            placeholder={tr("Chercher partout, ou lancer une commande…")}
            aria-label={tr("Chercher partout")}
            role="combobox"
            aria-expanded="true"
            aria-controls="pal-list"
            aria-activedescendant={shown[at] ? `pal-${shown[at]!.id}` : undefined}
            autoComplete="off"
            spellCheck={false}
            onChange={(e) => setQ(e.target.value)}
          />
          <kbd>{tr("Échap")}</kbd>
        </div>
        <ul id="pal-list" ref={list} className="pal-list" role="listbox" aria-label={tr("Résultats")}>
          {shown.length === 0 && !busy && <li className="pal-empty">{tr("Rien ne correspond à «")}{" "}{q} ».</li>}
          {shown.map((it, i) => {
            const head = it.group !== lastGroup;
            lastGroup = it.group;
            return (
              <li key={it.id} role="presentation">
                {head && <div className="pal-group">{it.group}</div>}
                <div
                  id={`pal-${it.id}`}
                  role="option"
                  aria-selected={i === at}
                  className={`pal-item${i === at ? " on" : ""}${it.snippet ? " tall" : ""}`}
                  onPointerMove={() => setAt(i)}
                  onClick={() => void pick(it)}
                >
                  <Icon name={it.icon} size={16} />
                  <span className="pal-label">
                    {it.label}
                    {it.snippet && (
                      <span className="pal-snippet">
                        {snippetParts(it.snippet).map((x, n) => (x.hit ? <mark key={n}>{x.text}</mark> : <span key={n}>{x.text}</span>))}
                      </span>
                    )}
                  </span>
                  {it.hint && it.showHint && <span className="pal-hint">{it.hint}</span>}
                </div>
              </li>
            );
          })}
          {busy && <li className="pal-busy" role="status"><span className="spinner" aria-hidden="true" />{busy === "docs" ? tr("Recherche dans les documents…") : tr("Recherche…")}</li>}
        </ul>
        <div className="pal-foot" aria-hidden="true">
          <span><kbd>↑</kbd><kbd>↓</kbd>{" "}{tr("naviguer")}</span>
          <span><kbd>↵</kbd>{" "}{tr("ouvrir")}</span>
          <span className="pal-spacer" />
          <span><kbd>Ctrl</kbd><kbd>K</kbd></span>
        </div>
      </div>
    </div>,
    document.body,
  );
}
