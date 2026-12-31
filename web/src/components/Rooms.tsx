"use client";

import { agentName } from "@/lib/agentName";
import { colon, tr } from "@/lib/i18n";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import Link from "next/link";
import { Markdown } from "./Markdown";
import { Icon } from "./Icon";
import { Menu } from "./Menu";
import { EffortGauge } from "./EffortGauge";
import { effortLabel } from "@/lib/models";

/** Les niveaux d'un salon : ses membres ont chacun leur modèle. */
const ROOM_EFFORTS = ["low", "medium", "high", "xhigh", "max"];
import { APPROVAL_HELP, APPROVAL_MODES, BarSelect, PlusRow, SettingsMenu, SPEEDS } from "./ComposerControls";
import {
  approveRoom,
  capabilities,
  continueRoom,
  discussionOf,
  DISCUSSIONS,
  DURATIONS,
  durationOf,
  OPEN_DISCUSSION,
  createRoom,
  createRoomFromWorkspace,
  disbandRoom,
  handleFor,
  linesOf,
  unseen,
  listRooms,
  pausedDiscussion,
  renameRoom,
  retryRoom,
  ROOM_PICK_KEY,
  roomLog,
  roomState,
  sendToRoom,
  setRoomSettings,
  triggerLabel,
  stopRoom,
  type Capabilities,
  type DriverStatus,
  type Line,
  type Member,
  type Room,
  type RoomSettings,
  type RoomEvent,
} from "@/lib/rooms";
import { errorText } from "@/lib/rpc";
import { useMobileRef, useTouch } from "@/lib/useMobile";
import { sendsOnEnter } from "@/lib/enter";
import { useDraft } from "@/lib/useDraft";
import { useUrlSelection } from "@/lib/urlSelection";
import { listBoards, type Board } from "@/lib/kanban";
import { useConvState } from "@/lib/useConversation";
import { useDialogs } from "./Dialogs";
import { listWorkspaces, roomSeats, wsId, type SharedWorkspace } from "@/lib/workspaces";
import { reveal } from "./settings/common";
import { Info } from "./Info";

function NewRoom({ caps, onCreated, onCancel }: { caps: Capabilities; onCreated: (r: Room) => void; onCancel: () => void }) {
  const [name, setName] = useState("");
  const [picked, setPicked] = useState<Record<string, string>>({}); // agent → handle
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  const members: Member[] = Object.entries(picked).map(([profile, handle]) => ({
    member_id: handle,
    profile,
    handle,
  }));
  return (
    <form
      className="panel form"
      onSubmit={(e) => {
        e.preventDefault();
        setBusy(true);
        setErr("");
        createRoom(name.trim(), members)
          .then((r) => onCreated(r.room))
          .catch((x) => setErr(errorText(x)))
          .finally(() => setBusy(false));
      }}
    >
      <label>
        {tr("Nom du salon")}
        <input className="input" value={name} onChange={(e) => setName(e.target.value)} required maxLength={200} />
      </label>
      <div>
        <div className="card-title">{tr("Membres (un agent ne siège qu'une fois)")}</div>
        {caps.seatable_profiles.map((p) => (
          <div key={p} className="member-row">
            <label className="check">
              <input
                type="checkbox"
                checked={p in picked}
                onChange={(e) => {
                  const next = { ...picked };
                  if (e.target.checked) next[p] = handleFor(p);
                  else delete next[p];
                  setPicked(next);
                }}
              />{" "}
              {agentName(p)}
            </label>
            {p in picked && (
              <span className="handle">
                @
                <input
                  className="input narrow"
                  aria-label={tr("Handle de {0}", agentName(p))}
                  value={picked[p]}
                  onChange={(e) => setPicked({ ...picked, [p]: e.target.value.replace(/[^A-Za-z0-9._:-]/g, "") })}
                />
              </span>
            )}
          </div>
        ))}
      </div>
      {err && <div className="error small">{err}</div>}
      <div className="card-actions">
        <button className="btn primary" disabled={busy || !name.trim() || members.length === 0 || members.some((m) => !m.handle)}>
          {tr("Créer")}
        </button>
        <button type="button" className="btn" onClick={onCancel}>
          {tr("Annuler")}
        </button>
      </div>
    </form>
  );
}

function RoomView({ room, onChanged, onGone, onBack }: { room: Room; onChanged: () => void; onGone: () => void; onBack: () => void }) {
  const [lines, setLines] = useState<Line[]>([]);
  const [status, setStatus] = useState<DriverStatus | undefined>();
  const [settings, setSettings] = useState<RoomSettings | undefined>(room.settings);
  const [boards, setBoards] = useState<Board[]>([]);
  const { ask, confirm, dialogs } = useDialogs();
  // L'espace partagé du salon : pour y renvoyer, et signaler les agents qui y sont entrés après la création du salon.
  const [ws, setWs] = useState<SharedWorkspace | null>(null);
  useEffect(() => {
    setWs(null);
    if (!room.workspace) return;
    let live = true;
    listWorkspaces(room.members[0]?.profile ?? "default")
      .then((l) => live && setWs(l.find((w) => w.name === room.workspace) ?? null))
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [room.workspace, room.room_id]); // eslint-disable-line react-hooks/exhaustive-deps
  const absent = ws ? roomSeats(ws).filter((p) => !room.members.some((m) => m.profile === p)) : [];
  useEffect(() => {
    listBoards()
      .then((r) => setBoards(r.boards.filter((b) => !b.archived)))
      .catch(() => undefined);
  }, []);
  const touch = useTouch();
  // Un brouillon par salon, gardé dans le navigateur.
  const [draft, setDraft] = useDraft(`room:${room.room_id}`);
  const latest = useRef(draft);
  latest.current = draft;
  const box = useRef<HTMLTextAreaElement>(null);
  /** Ajoute une mention et rend la main au champ : on continue la phrase sans le recliquer. */
  const mention = (handle: string) => {
    const d = latest.current;
    setDraft(`${d}${d && !d.endsWith(" ") ? " " : ""}@${handle} `);
    box.current?.focus();
  };
  const acting = useRef(false);
  // Deux erreurs distinctes : la lecture périodique efface la sienne quand elle repasse, pas celle d'une action.
  const [err, setErr] = useState("");
  const [offline, setOffline] = useState("");
  const [loaded, setLoaded] = useState(false);
  const stick = useRef(true);
  const [name, setName] = useState(room.name);
  const seq = useRef(0);
  const shownRoom = useRef(room.room_id);
  shownRoom.current = room.room_id;
  const allEvents = useRef<RoomEvent[]>([]);
  const [paused, setPaused] = useState<{ discussionId: string; grant: number; byDuration: boolean } | null>(null);
  const end = useRef<HTMLDivElement>(null);
  const who = useMemo(() => new Map(room.members.map((m) => [m.member_id, m])), [room.members]);
  const label = (id?: string) => (id ? (who.get(id)?.display_name ?? who.get(id)?.handle ?? id) : "");

  const poll = useCallback(async () => {
    try {
      const [log, state] = await Promise.all([roomLog(room.room_id, seq.current), roomState(room.room_id)]);
      if (shownRoom.current !== room.room_id) return; // un autre salon a été ouvert entre-temps
      // La lecture qui suit un envoi croise la lecture périodique : chaque événement n'est pris qu'une fois.
      const fresh = unseen(log.events, seq.current);
      if (fresh.length) {
        seq.current = Math.max(seq.current, ...fresh.map((e) => e.seq));
        allEvents.current = [...allEvents.current, ...fresh].slice(-2000);
        setPaused(pausedDiscussion(allEvents.current));
        setLines((cur) => [...cur, ...linesOf(fresh)]);
      }
      setStatus(state.driver_status);
      if (state.room.settings) setSettings(state.room.settings);
      setOffline("");
      setLoaded(true);
    } catch (e) {
      if (shownRoom.current === room.room_id) setOffline(errorText(e));
    }
  }, [room.room_id]);

  useEffect(() => {
    seq.current = 0;
    allEvents.current = [];
    setPaused(null);
    setLines([]);
    setStatus(undefined);
    setName(room.name);
    setErr("");
    setLoaded(false);
    stick.current = true;
    void poll();
    const t = setInterval(() => {
      if (!document.hidden) void poll();
    }, 1500);
    return () => clearInterval(t);
  }, [room.room_id, room.name, poll]);

  useEffect(() => {
    // Suit la discussion, sauf si la personne relit plus haut.
    if (stick.current) end.current?.scrollIntoView({ block: "end" });
  }, [lines.length, status?.pending_actions.length]);

  const send = () => {
    const text = draft.trim();
    if (!text) return;
    setDraft("");
    setErr("");
    stick.current = true;
    sendToRoom(room.room_id, text)
      .then(poll)
      .catch((e) => {
        setErr(tr("Message non envoyé : {0}", errorText(e)));
        // Rien n'est perdu : le texte revient dans le champ, devant ce qui a pu être tapé depuis.
        setDraft(latest.current.trim() ? `${text}\n${latest.current}` : text);
      });
  };
  // Une action à la fois : un double clic sur « Une fois » enverrait un deuxième accord, refusé avec une erreur.
  const act = async (fn: () => Promise<unknown>) => {
    if (acting.current) return;
    acting.current = true;
    setErr("");
    try {
      await fn();
      await poll();
    } catch (e) {
      setErr(errorText(e));
    } finally {
      acting.current = false;
    }
  };

  const setOpt = (patch: { effort?: string; fast?: boolean; approval_mode?: string; rounds?: number; member_messages?: number; open?: boolean; duration_s?: number; kanban_board?: string | null }) =>
    setRoomSettings(room.room_id, patch)
      .then((r) => setSettings(r.settings))
      .catch((e) => setErr(errorText(e)));

  const working = status?.working || (status?.counts.queued ?? 0) > 0;

  return (
    <section className="page room">
      <header className="page-head">
        <button type="button" className="icon-btn back-btn" aria-label={tr("Retour aux salons")} title={tr("Retour aux salons")} onClick={onBack}>
          <Icon name="chevronRight" size={18} className="flip" />
        </button>
        <div className="grow">
          <h1>{room.name}</h1>
          <div className="muted small">
            {room.members.map((m) => `@${m.handle}`).join("  ")}
            {room.workspace && (
              <>
                {" · "}
                <Link className="link-btn" href={`/projects/?id=${encodeURIComponent(wsId(room.workspace))}`} title={tr("Ouvrir l'espace partagé : accès, projets et fichiers")}>
                  {tr("espace partagé « {0} »", room.workspace)}
                </Link>
              </>
            )}
          </div>
        </div>
        <div className="card-actions">
          <Menu
            label={tr("Actions du salon")}
            items={[
              {
                label: tr("Renommer"),
                icon: "pencil",
                onSelect: () =>
                  void ask({ title: tr("Renommer le salon"), label: tr("Nouveau nom du salon"), value: name, ok: tr("Renommer") }).then((n) => {
                    if (n && n !== room.name) void act(() => renameRoom(room.room_id, n).then(onChanged));
                  }),
              },
              { kind: "separator" },
              {
                label: tr("Dissoudre le salon"),
                icon: "trash",
                danger: true,
                onSelect: () =>
                  void confirm({
                    title: tr("Dissoudre « {0} » ?", room.name),
                    help: tr("Le fil et les sessions cachées des membres sont supprimés."),
                    ok: tr("Dissoudre le salon"),
                    danger: true,
                  }).then((ok) => {
                    if (ok)
                      disbandRoom(room.room_id)
                        .then(onGone)
                        .catch((e) => setErr(errorText(e)));
                  }),
              },
            ]}
          />
        </div>
      </header>
      {(err || offline) && <div className="banner error" role="alert">{err || offline}</div>}
      {ws && absent.length > 0 && (
        <div className="banner">
          {tr("{0} ne siège pas dans ce salon.", absent.join(", "))} <Info about={tr("Salons")}>{tr("{0} a rejoint l'espace « {1} » mais ne siège pas dans ce salon, dont les membres ne suivent pas l'espace (choisis à la main, ou avant les prochaines invitations).", absent.join(", "), ws.name)}</Info>{" "}
          <button
            type="button"
            className="link-btn"
            onClick={() =>
              void ask({
                title: tr("Nouveau salon avec les membres actuels"),
                help: tr("Ce salon reste tel quel ; le nouveau réunit les agents de l'espace « {0} » d'aujourd'hui.", ws.name),
                label: tr("Nom du salon"),
                value: tr("{0} (à jour)", room.name),
                ok: tr("Créer le salon"),
              }).then((n) => {
                if (!n) return;
                createRoomFromWorkspace(n, ws.name, ws.owner)
                  .then((r) => {
                    try {
                      sessionStorage.setItem(ROOM_PICK_KEY, r.room.room_id);
                    } catch {
                      /* sans mémoire : le salon s'ouvre sur le premier de la liste */
                    }
                    onChanged();
                  })
                  .catch((e) => setErr(errorText(e)));
              })
            }
          >
            {tr("Créer un salon avec les membres actuels")}
          </button>
        </div>
      )}

      <div
        className="transcript"
        onScroll={(e) => {
          const el = e.currentTarget;
          stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 120;
        }}
      >
        {!loaded && !offline && <p className="muted center">{tr("Chargement…")}</p>}
        {loaded && lines.length === 0 && <p className="muted center">{tr("Écrivez un message : sans @mention, tout le salon répond.")}</p>}
        {lines.map((l) =>
          l.kind === "user" && l.trigger ? (
            <div key={l.seq} className="card trigger-msg">
              <div className="speaker"><Icon name="clock" size={14} /> {triggerLabel(l.trigger)}</div>
              <Markdown text={l.text} />
            </div>
          ) : l.kind === "user" ? (
            <div key={l.seq} className="msg user">
              <div className="bubble">{l.text}</div>
            </div>
          ) : l.kind === "member" ? (
            <div key={l.seq} className="msg assistant">
              <div className="speaker">{label(l.memberId)}</div>
              <Markdown text={l.text} />
            </div>
          ) : (
            <div key={l.seq} className={`note ${l.level}`}>
              {l.memberId ? `${label(l.memberId)}${colon()}` : ""}
              {l.text}
            </div>
          ),
        )}
        {status?.pending_actions.map((a) =>
          a.kind === "approval" ? (
            <div key={`${a.task_id}:${a.request_id}`} className="card approval">
              <div className="card-title">
                <Icon name="alert" size={14} /> {label(a.member_id)}{" "}{tr("demande l'accord")}{a.approval.description ? ` — ${a.approval.description}` : ""}
              </div>
              <pre className="cmd">{a.approval.command}</pre>
              <div className="card-actions">
                <button className="btn" onClick={() => void act(() => approveRoom(room.room_id, a, "once"))}>
                  {tr("Une fois")}
                </button>
                <button className="btn danger" onClick={() => void act(() => approveRoom(room.room_id, a, "deny"))}>
                  {tr("Refuser")}
                </button>
              </div>
              <div className="muted small">{tr("Dans un salon : une fois ou refuser (pas de « toujours »).")}</div>
            </div>
          ) : (
            <div key={`${a.task_id}:retry`} className="card">
              <div className="card-title">{tr("Le tour de")}{" "}{label(a.member_id)}{" "}{tr("n'a pas fini (redémarrage du serveur ?)")}</div>
              <div className="card-actions">
                <button className="btn" onClick={() => void act(() => retryRoom(room.room_id, a))}>
                  {tr("Rejouer")}
                </button>
              </div>
            </div>
          ),
        )}
        {paused && !working && (
          <div className="card">
            <div className="card-title">
              {paused.byDuration ? tr("La discussion s'est arrêtée à sa durée limite") : tr("La discussion s'est arrêtée à son plafond")} ({paused.grant - 1}{tr("/5 reprises déjà accordées).")}{" "}
              <Info>{tr("Les réglages « Discussion » et « Durée » de la zone de saisie l'allongent.")}</Info>
            </div>
            <div className="card-actions">
              <button className="btn" onClick={() => void act(() => continueRoom(room.room_id, paused.discussionId))}>
                {tr("Continuer")}
              </button>
            </div>
          </div>
        )}
        {working && (
          <div className="status muted small">
            {status?.member_activity.length ? tr("{0} répond…", status.member_activity.map((m) => label(m.member_id)).join(", ")) : tr("en attente d'un créneau…")}
          </div>
        )}
        <div ref={end} />
      </div>

      <div className="chips">
        {room.members.map((m) => (
          <button key={m.member_id} className="chip" type="button" onClick={() => mention(m.handle)}>
            @{m.handle}
          </button>
        ))}
        <button className="chip" type="button" onClick={() => mention("all")}>
          {tr("@all")}
        </button>
      </div>
      <form
        className="composer-box room-composer"
        onSubmit={(e) => {
          e.preventDefault();
          send();
        }}
      >
        <div className="composer-card">
          <textarea
            ref={box}
            rows={1}
            enterKeyHint={touch ? "enter" : "send"}
            value={draft}
            aria-label={tr("Message au salon")}
            placeholder={tr("Écrire au salon… (@handle)")}
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              if (sendsOnEnter(e, touch)) {
                e.preventDefault();
                send();
              }
            }}
          />
          <div className="composer-bar">
            <SettingsMenu label={tr("Réglages du salon")} effort={settings?.effort && settings.effort !== "none" ? effortLabel(settings.effort) : undefined} title={tr("Réglages du salon : autonomie, effort, vitesse, longueur et durée des discussions, tableau suivi")}>
              {() => (
                <>
                  <PlusRow>
                  <BarSelect
                    label={tr("Autonomie")}
                    title={tr("{0} « Celle de l'agent » : la politique propre à chaque membre.", APPROVAL_HELP)}
                    value={settings?.approval_mode ?? "default"}
                    options={[{ value: "default", label: tr("Autonomie : celle de l'agent") }, ...APPROVAL_MODES]}
                    onChange={(v) => void setOpt({ approval_mode: v })}
                  />
                  </PlusRow>
                  <PlusRow label={tr("Effort")}>
                    <EffortGauge
                      value={settings?.effort && settings.effort !== "none" ? settings.effort : ""}
                      levels={ROOM_EFFORTS}
                      auto="medium"
                      autoHint={tr("Chaque agent garde le niveau médian de son modèle. Un niveau choisi ici vaut pour tous, au plus proche de ce que leur modèle accepte.")}
                      onChange={(v) => void setOpt({ effort: v || "none" })}
                    />
                  </PlusRow>
                  <PlusRow>
                  <BarSelect
                    label={tr("Vitesse")}
                    title={tr("Mode rapide de tous les membres, pour leurs prochains tours (si leur modèle déclare un fast_tier)")}
                    value={settings?.fast ? "fast" : "normal"}
                    options={SPEEDS}
                    onChange={(v) => void setOpt({ fast: v === "fast" })}
                  />
                  </PlusRow>
                  <PlusRow>
                  <BarSelect
                    label={tr("Longueur des discussions")}
                    title={tr("Jusqu'où les membres peuvent se répondre après un message. Courte 3/10, normale 6/30, longue 10/60, très longue 20/100 (tours de discussion / tours de membres). Illimitée : aucun plafond de tours, la discussion s'arrête quand plus personne n'est cité (ou au bouton Stop). Chaque tour est un appel au modèle.")}
                    value={discussionOf(settings)}
                    options={[
                      ...(discussionOf(settings) === "custom" ? [{ value: "custom", label: `${settings?.rounds}/${settings?.member_messages}` }] : []),
                      ...DISCUSSIONS.map((d) => ({ value: d.value, label: tr("Discussion {0}", d.label.toLowerCase()) })),
                      { value: OPEN_DISCUSSION, label: tr("Discussion sans plafond") },
                    ]}
                    onChange={(v) => {
                      if (v === OPEN_DISCUSSION) return void setOpt({ open: true });
                      const d = DISCUSSIONS.find((x) => x.value === v);
                      if (d) void setOpt({ open: false, rounds: d.rounds, member_messages: d.member_messages });
                    }}
                  />
                  </PlusRow>
                  <PlusRow>
                  <BarSelect
                    label={tr("Durée limite d'une discussion")}
                    title={tr("Une discussion s'arrête (avec un bouton Continuer) après cette durée, même si des membres sont encore cités. Sans limite : aucune.")}
                    value={durationOf(settings)}
                    options={[
                      ...(durationOf(settings) === "custom" ? [{ value: "custom", label: `${Math.round((settings?.duration_s ?? 0) / 60)} min` }] : []),
                      ...DURATIONS.map((d) => ({ value: d.value, label: d.s === 0 ? d.label : tr("Durée {0}", d.label) })),
                    ]}
                    onChange={(v) => {
                      const d = DURATIONS.find((x) => x.value === v);
                      if (d) void setOpt({ duration_s: d.s });
                    }}
                  />
                  </PlusRow>
                  <PlusRow>
                  <BarSelect
                    label={tr("Tableau de tâches suivi")}
                    title={tr("Le salon annonce les tâches terminées, bloquées ou abandonnées de ce tableau de tâches (seulement ce qui arrive après le choix), et ses membres peuvent réagir.")}
                    value={settings?.kanban_board ?? ""}
                    options={[
                      { value: "", label: tr("Tableau lié : aucun") },
                      ...(settings?.kanban_board && !boards.some((b) => b.slug === settings.kanban_board) ? [{ value: settings.kanban_board, label: tr("Tableau lié : {0}", settings.kanban_board) }] : []),
                      ...boards.map((b) => ({ value: b.slug, label: tr("Tableau lié : {0}", b.name) })),
                    ]}
                    onChange={(v) => void setOpt({ kanban_board: v || null })}
                  />
                  </PlusRow>
                </>
              )}
            </SettingsMenu>
            <span className="bar-spacer" />
            {working && (
              <button type="button" className="send stop" aria-label={tr("Arrêter")} title={tr("Arrêter")} onClick={() => void act(() => stopRoom(room.room_id))}>
                <Icon name="stop" size={16} />
              </button>
            )}
            {(!working || !!draft.trim()) && (
              <button type="submit" className="send" aria-label={tr("Envoyer")} title={tr("Envoyer (Entrée)")} disabled={!draft.trim()}>
                <Icon name="arrowUp" size={18} />
              </button>
            )}
          </div>
        </div>
      </form>
      {dialogs}
    </section>
  );
}

export function Rooms() {
  const st = useConvState();
  const [caps, setCaps] = useState<Capabilities | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [rooms, setRooms] = useState<Room[]>([]);
  const [selected, setSelected] = useState("");
  useUrlSelection(selected, setSelected);
  const [creating, setCreating] = useState(false);
  const [err, setErr] = useState("");
  // Sur téléphone la liste et le salon s'affichent tour à tour (jamais l'un au-dessus de l'autre) : pas de
  // salon ouvert d'office, la liste d'abord.
  const mobile = useMobileRef();

  const refresh = useCallback(async () => {
    try {
      const [c, list] = await Promise.all([capabilities(), listRooms()]);
      setCaps(c);
      setRooms(list);
      setLoaded(true);
      let pick = "";
      try {
        pick = sessionStorage.getItem(ROOM_PICK_KEY) ?? "";
        sessionStorage.removeItem(ROOM_PICK_KEY);
      } catch {
        /* sans mémoire : pas de présélection */
      }
      setSelected((cur) => (pick && list.some((r) => r.room_id === pick) ? pick : list.some((r) => r.room_id === cur) ? cur : mobile.current ? "" : (list[0]?.room_id ?? "")));
      setErr("");
    } catch (e) {
      setErr(errorText(e));
    }
  }, []);

  useEffect(() => {
    if (st.conn === "open") void refresh();
  }, [st.conn, refresh]);

  const current = rooms.find((r) => r.room_id === selected);
  // « detail » : sur téléphone, un salon (ou le formulaire) occupe tout l'écran ; « list » : la liste seule.
  const view = creating || current ? "detail" : "list";

  return (
    <div className="organise">
    <div className={`page-layout split rooms ${view}`}>
      <aside className="side-list" aria-label={tr("Salons")}>
        <div className="side-head stack-sm">
          <h1 className="side-title">{tr("Salons")}</h1>
          <button className="btn primary wide" disabled={!caps?.driver} onClick={() => setCreating(true)}>
            <Icon name="plus" size={16} />
            {tr("Nouveau salon")}
          </button>
        </div>
        <ul className="sessions">
          {rooms.map((r) => (
            <li key={r.room_id} className={r.room_id === selected ? "current" : ""}>
              <button
                className="session-pick"
                onClick={() => {
                  setSelected(r.room_id);
                  setCreating(false);
                }}
              >
                <span className="session-title">
                  <Icon name="rooms" size={16} />
                  <span className="grow">{r.name}</span>
                </span>
                <span className="muted small">
                  {r.members.map((m) => `@${m.handle}`).join(" ")}
                  {r.workspace && ` · ${r.workspace}`}
                </span>
              </button>
            </li>
          ))}
          {!loaded && !err && <li className="muted pad">{tr("Chargement…")}</li>}
          {loaded && rooms.length === 0 && !err && (
            <li className="muted pad">
              {tr("Aucun salon.")}
            </li>
          )}
        </ul>
      </aside>
      <div className="page-col">
        {err && <div className="banner error">{err}</div>}
        {caps && !caps.driver && (
          <div className="banner"><span>{tr("Les salons sont désactivés sur ce serveur (")}<code>rooms.enabled</code>{" "}{tr("dans config.yaml) : lecture seule.")}</span></div>
        )}
        {creating && caps && (
          <section className="page" ref={reveal}>
            <NewRoom
              caps={caps}
              onCancel={() => setCreating(false)}
              onCreated={(r) => {
                setCreating(false);
                setSelected(r.room_id);
                void refresh();
              }}
            />
          </section>
        )}
        {!creating && current && (
          <RoomView
            key={current.room_id}
            room={current}
            onChanged={() => void refresh()}
            onBack={() => setSelected("")}
            onGone={() => {
              setSelected("");
              void refresh();
            }}
          />
        )}
        {!creating && !current && !err && loaded && (
          <section className="page">
            <p className="muted pad">
              {tr("Un salon réunit plusieurs agents qui se répondent.")}{" "}
              <Info about={tr("Salons")}>{tr("Un salon réunit plusieurs agents (bots) qui se répondent. Chaque membre garde sa propre session cachée ; un message sans @mention s'adresse à tous.")}</Info>
            </p>
          </section>
        )}
      </div>
    </div>
    </div>
  );
}
