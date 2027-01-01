"use client";

import { agentName } from "@/lib/agentName";
import { tr } from "@/lib/i18n";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { SessionRow } from "@/lib/conversation";
import {
  ago,
  deleteSession,
  exportSession,
  findTerm,
  groupRows,
  importSessions,
  patchSession,
  searchSessions,
  type SearchSort,
  sessionPage,
  sessionLabel,
  snippetParts,
  type SearchHit,
} from "@/lib/sessions";
import { useConv, useConvState } from "@/lib/useConversation";
import { useDraftKeys } from "@/lib/useDraft";
import { errorText } from "@/lib/rpc";
import { isRefused } from "@/lib/reconnect";
import { FIND_EVENT } from "./CommandPalette";
import { TAB_GONE_EVENT } from "@/lib/sessionTabs";
import { useLive } from "@/lib/useLive";
import { shortRepo } from "@/lib/code";
import { endCodeSession } from "./CodeBar";
import { useDialogs } from "./Dialogs";
import { Icon } from "./Icon";
import { Menu } from "./Menu";

/** Le dernier segment du dossier de travail : de quoi reconnaître le projet d'un coup d'œil. */
const folderOf = (cwd?: string | null) => (cwd ? cwd.replace(/\/+$/, "").split("/").pop() || "" : "");

const PAGE = 100;

export function Sidebar({ onPick }: { onPick?: () => void }) {
  const conv = useConv();
  const st = useConvState();
  const drafts = useDraftKeys();
  // La conversation ouverte se suit à la seconde ; les autres, d'après le serveur.
  const live = useLive();
  const stateOf = (id: string): "ask" | "run" | "" => {
    if (id === st.storedId) return st.cards.length > 0 ? "ask" : st.running ? "run" : "";
    const l = live.find((x) => x.id === id);
    return l ? (l.waiting ? "ask" : "run") : "";
  };
  const [rows, setRows] = useState<SessionRow[]>([]);
  const [filter, setFilter] = useState("");
  const [error, setError] = useState("");
  const [hits, setHits] = useState<SearchHit[] | null>(null);
  const [sort, setSort] = useState<SearchSort>("relevance");
  const [missing, setMissing] = useState("");
  const [loaded, setLoaded] = useState(false);
  const [renaming, setRenaming] = useState<string | null>(null);
  // La liste montre les conversations archivées à la place des autres : on les y relit, et on les en sort.
  const [archived, setArchived] = useState(false);
  const [limit, setLimit] = useState(PAGE);
  const [total, setTotal] = useState(0);
  const { confirm, dialogs } = useDialogs();
  const asked = useRef(0);
  const fileInput = useRef<HTMLInputElement>(null);

  const refresh = useCallback(async () => {
    const n = ++asked.current;
    try {
      const page = await sessionPage({ limit, archived });
      if (n !== asked.current) return;
      setRows(page.sessions);
      setTotal(page.total);
      setError("");
      setLoaded(true);
    } catch (e) {
      if (n === asked.current) setError(errorText(e));
    }
  }, [limit, archived]);

  // « Nouvelle conversation » ouvre l'écran vide : profil, projet, modèle… se règlent dans la barre, et la session
  // s'ouvre au premier message.
  const handleNewConversation = () => {
    conv.startDraft();
    onPick?.();
  };

  // Rechargée à la connexion, et après chaque tour (le titre et l'aperçu changent).
  useEffect(() => {
    if (st.conn === "open") void refresh();
  }, [st.conn, st.running, st.title, refresh]);
  // Un tour qui commence ou finit dans une autre conversation change aussi la liste (titre, aperçu, non lu).
  const liveKey = live.map((l) => l.id).join(" ");
  useEffect(() => {
    if (conv.getState().conn === "open") void refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [liveKey]);

  // Recherche plein texte côté serveur (dans les messages), à partir de deux caractères.
  useEffect(() => {
    const q = filter.trim();
    if (q.length < 2) return setHits(null);
    let live = true;
    const t = setTimeout(() => {
      searchSessions(q, sort)
        .then((r) => {
          if (!live) return;
          setHits(r.closest?.results ?? r.results);
          setMissing(r.closest?.missing ?? "");
        })
        .catch((e) => live && setError(errorText(e)));
    }, 250);
    return () => {
      live = false;
      clearTimeout(t);
    };
  }, [filter, sort]);

  const shown = useMemo(() => {
    const f = filter.trim().toLowerCase();
    return f ? rows.filter((r) => `${sessionLabel(r)} ${r.preview ?? ""}`.toLowerCase().includes(f)) : rows;
  }, [rows, filter]);
  const groups = useMemo(() => groupRows(shown), [shown]);

  const current = st.opening?.storedId ?? st.storedId;
  const showArchived = (on: boolean) => {
    setArchived(on);
    setLimit(PAGE);
    setLoaded(false);
  };

  const act = async (fn: () => Promise<void>) => {
    try {
      await fn();
      await refresh();
    } catch (e) {
      setError(errorText(e));
    }
  };

  return (
    <aside className="sidebar" aria-label={tr("Conversations")}>
      <div className="sidebar-head">
        <button type="button" className="btn primary wide" onClick={handleNewConversation}>
          <Icon name="plus" size={16} />
          {tr("Nouvelle conversation")}
        </button>
        <label className="search">
          <Icon name="search" size={15} />
          <input
            placeholder={tr("Rechercher dans les messages")}
            aria-label={tr("Rechercher dans les conversations")}
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            onKeyDown={(e) => {
              if (e.key !== "Escape" || !filter) return;
              e.preventDefault();
              setFilter("");
            }}
          />
          {filter && (
            <button type="button" className="icon-btn" aria-label={tr("Effacer la recherche")} title={tr("Effacer la recherche (Échap)")} onClick={() => setFilter("")}>
              <Icon name="close" size={13} />
            </button>
          )}
        </label>
      </div>
      {error && (
        <div className="inline-error" role="alert">
          <Icon name="alert" size={15} />
          <span>{error}</span>
        </div>
      )}
      <div
        className="session-scroll"
        onKeyDown={(e) => {
          // Flèches : d'une conversation à la suivante (Début/Fin : première/dernière), sans quitter le clavier.
          if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(e.key) || !(e.target instanceof HTMLElement) || !e.target.matches(".session-pick, .hit-pick, .session-pick *")) return;
          const items = [...e.currentTarget.querySelectorAll<HTMLElement>(".session-pick")];
          const at = items.indexOf(e.target.closest(".session-pick") as HTMLElement);
          if (at < 0) return;
          const to = e.key === "Home" ? 0 : e.key === "End" ? items.length - 1 : Math.min(items.length - 1, Math.max(0, at + (e.key === "ArrowDown" ? 1 : -1)));
          e.preventDefault();
          items[to]?.focus();
        }}
      >
        {archived && !hits && <p className="muted small list-note">{tr("Archivées : elles restent lisibles et trouvables par la recherche.")}</p>}
        {!loaded && !error && !hits && !isRefused(st) && (
          <ul className="skeleton-list" aria-hidden>
            {[62, 78, 54, 70, 48].map((w, i) => (
              <li key={i}>
                <span className="skeleton" style={{ width: `${w}%` }} />
                <span className="skeleton thin" style={{ width: "34%" }} />
              </li>
            ))}
          </ul>
        )}
        {hits && (
          <ul className="sessions">
            {hits.length > 1 && (
              <li className="list-empty">
                <label>
                  {tr("Trier par")}{" "}
                  <select className="input search-sort" value={sort} onChange={(e) => setSort(e.target.value as SearchSort)}>
                    <option value="relevance">{tr("pertinence")}</option>
                    <option value="date">{tr("date")}</option>
                  </select>
                </label>
              </li>
            )}
            {missing && hits.length > 0 && <li className="list-empty">{tr("Aucune conversation n'a tous les mots. Sans « {0} » :", missing)}</li>}
            {hits.map((h) => (
              <li key={h.session_id} className={h.session_id === current ? "current" : ""}>
                <button
                  type="button"
                  className="session-pick"
                  onClick={() => {
                    // La conversation s'ouvre sur le passage trouvé, pas à la fin.
                    const term = findTerm(filter, h.snippet);
                    void conv.resume(h.session_id, h.title ?? "").then(
                      (ok) => ok && window.dispatchEvent(new CustomEvent(FIND_EVENT, { detail: term })),
                      (e: unknown) => setError(errorText(e)),
                    );
                    onPick?.();
                  }}
                >
                  <span className="session-title">{h.title || h.session_id}</span>
                  <span className="session-snippet">
                    {snippetParts(h.snippet).map((p, i) => (p.hit ? <mark key={i}>{p.text}</mark> : <span key={i}>{p.text}</span>))}
                  </span>
                </button>
              </li>
            ))}
            {hits.length === 0 && <li className="list-empty">{tr("Aucun message ne correspond à «")}{" "}{filter.trim()} ».</li>}
          </ul>
        )}
        {!hits &&
          loaded &&
          groups.map((g) => (
            <section key={g.label} aria-label={g.label}>
              <h3 className="group-label">{g.label}</h3>
              <ul className="sessions">
                {g.rows.map((r) => (
                  <li key={r.id} className={r.id === current ? "current" : ""}>
                    {renaming === r.id ? (
                      <input
                        className="rename"
                        autoFocus
                        defaultValue={sessionLabel(r)}
                        aria-label={tr("Nouveau titre")}
                        onFocus={(e) => e.currentTarget.select()}
                        // Sortir du champ enregistre, comme Entrée ; seul Échap annule.
                        onBlur={(e) => {
                          const t = e.currentTarget.value.trim();
                          setRenaming(null);
                          if (t && t !== sessionLabel(r) && e.currentTarget.dataset.cancel !== "1") void act(() => patchSession(r.id, { title: t }));
                        }}
                        onKeyDown={(e) => {
                          if (e.nativeEvent.isComposing) return;
                          if (e.key === "Escape") e.currentTarget.dataset.cancel = "1";
                          if (e.key === "Enter" || e.key === "Escape") e.currentTarget.blur();
                        }}
                      />
                    ) : (
                      <>
                        <button
                          type="button"
                          className="session-pick"
                          aria-current={r.id === current ? "true" : undefined}
                          onClick={() => {
                            void conv.resume(r.id, sessionLabel(r)).catch((e: unknown) => setError(errorText(e)));
                            onPick?.();
                          }}
                        >
                          <span className="session-title">
                            {r.unread && r.id !== st.storedId && !stateOf(r.id) && <span className="unread-dot" role="img" aria-label={tr("Réponse non lue")} />}
                            {sessionLabel(r)}
                          </span>
                          <span className="session-meta">
                            {stateOf(r.id) === "ask" ? (
                              <span className="live-tag ask">{tr("Attend votre réponse")}</span>
                            ) : stateOf(r.id) === "run" ? (
                              <span className="live-tag run">{tr("En cours…")}</span>
                            ) : (
                              ago(r.last_active)
                            )}
                            {r.source === "api" && <span className="session-where" title={tr("Ouverte par un programme, avec une clé d'API")}>API</span>}
                            {(r.source === "slack" || r.source === "teams") && <span className="session-where" title={tr("Ouverte depuis un fil de discussion")}>{r.source === "slack" ? "Slack" : "Teams"}</span>}
                            {r.code_repo && <span className="session-where code" title={r.code_repo}><Icon name="repo" size={12} />{shortRepo(r.code_repo)}</span>}
                            {folderOf(r.cwd) && <span className="session-where" title={r.cwd ?? undefined}>{folderOf(r.cwd)}</span>}
                            {r.profile && r.profile !== "default" && <span className="session-where">{agentName(r.profile)}</span>}
                            {drafts.has(r.id) && r.id !== st.storedId && <span className="draft-tag">{tr("Brouillon")}</span>}
                          </span>
                        </button>
                        <span className="session-actions">
                          <Menu
                            label={tr("Actions pour {0}", sessionLabel(r))}
                            items={[
                              {
                                label: r.pinned ? tr("Désépingler") : tr("Épingler"),
                                icon: "pin",
                                onSelect: () => void act(() => patchSession(r.id, { pinned: !r.pinned })),
                              },
                              { label: tr("Renommer"), icon: "pencil", onSelect: () => setRenaming(r.id) },
                              { label: tr("Exporter (JSON)"), icon: "download", onSelect: () => void act(() => exportSession(r.id, sessionLabel(r))) },
                              { label: archived ? tr("Désarchiver") : tr("Archiver"), icon: "archive", onSelect: () => void act(async () => void (r.code_repo && !archived ? await endCodeSession(r.id, sessionLabel(r)) : await patchSession(r.id, { archived: !archived }))) },
                              { kind: "separator" },
                              {
                                label: tr("Supprimer"),
                                icon: "trash",
                                danger: true,
                                onSelect: async () => {
                                  if (!(await confirm({ title: tr("Supprimer « {0} » ?", sessionLabel(r)), help: tr("Effacée définitivement. Archivez-la pour la garder."), ok: tr("Supprimer"), danger: true }))) return;
                                  void act(async () => {
                                    await deleteSession(r.id);
                                    window.dispatchEvent(new CustomEvent(TAB_GONE_EVENT, { detail: r.id }));
                                    if (r.id === conv.getState().storedId) conv.startDraft();
                                  });
                                },
                              },
                            ]}
                          />
                        </span>
                      </>
                    )}
                  </li>
                ))}
              </ul>
            </section>
          ))}
        {!hits && loaded && !filter.trim() && rows.length < total && (
          <button type="button" className="btn ghost wide more" onClick={() => setLimit((n) => n + PAGE)}>
            {tr("Afficher les plus anciennes ({0} sur {1})", rows.length, total)}
          </button>
        )}
        {!hits && loaded && shown.length === 0 && !error && (
          <div className="list-empty">
            {archived && !filter.trim() ? (
              tr("Aucune conversation archivée.")
            ) : filter.trim() ? (
              <>{tr("Aucune conversation ne correspond à «")}{" "}{filter.trim()} ».</>
            ) : (
              <>
                <strong>{tr("Aucune conversation")}</strong>
              </>
            )}
          </div>
        )}
      </div>
      <div className="sidebar-foot">
        <input
          ref={fileInput}
          type="file"
          accept="application/json,.json"
          hidden
          onChange={(e) => {
            const f = e.target.files?.[0];
            e.target.value = "";
            if (!f) return;
            void act(async () => {
              const r = await importSessions(f);
              conv.note(tr("import : {0} session(s) ajoutée(s), {1} ignorée(s)", r.imported, r.skipped));
            });
          }}
        />
        <button type="button" className="btn ghost wide" aria-pressed={archived} onClick={() => showArchived(!archived)}>
          <Icon name={archived ? "chat" : "archive"} size={15} />
          {archived ? tr("Revenir aux conversations") : tr("Conversations archivées")}
        </button>
        <button type="button" className="btn ghost wide" onClick={() => fileInput.current?.click()}>
          <Icon name="upload" size={15} />
          {tr("Importer une session")}
        </button>
      </div>
      {dialogs}
    </aside>
  );
}
