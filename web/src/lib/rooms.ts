import { agentName } from "@/lib/agentName";
import { tr } from "@/lib/i18n";
// Salons de bots (« Group Chat ») : plusieurs profils qui se répondent par @handle
// (voir crates/server/src/methods/groups.rs et rooms.rs). Pas d'événement poussé : on relit le journal.

import { rpc, uid } from "./rpc";

/** Salon à ouvrir à l'arrivée sur la page Salons (posé par « Créer un salon » depuis un workspace). */
export const ROOM_PICK_KEY = "neo.rooms.pick";

export type RoomSettings = {
  effort: string;
  fast: boolean;
  approval_mode: string;
  /** Longueur de discussion en vigueur (celle du salon, sinon celle du serveur) et défauts du serveur. */
  rounds: number;
  member_messages: number;
  default_rounds: number;
  default_member_messages: number;
  /** Salon ouvert : aucun plafond de tours (une discussion s'arrête quand plus personne n'est cité, ou au Stop). */
  open: boolean;
  /** Durée limite d'une discussion, en secondes ; null : sans limite. */
  duration_s: number | null;
  /** Tableau Kanban suivi par le salon (tâches terminées, bloquées, abandonnées annoncées) ; null : aucun. */
  kanban_board: string | null;
};

/** Longueurs de discussion proposées : tours d'une discussion et tours de membres au plus. */
export const DISCUSSIONS = [
  { value: "short", label: tr("Courte"), rounds: 3, member_messages: 10 },
  { value: "normal", label: tr("Normale"), rounds: 6, member_messages: 30 },
  { value: "long", label: tr("Longue"), rounds: 10, member_messages: 60 },
  { value: "max", label: tr("Très longue"), rounds: 20, member_messages: 100 },
] as const;

/** Salon ouvert : un canal sans plafond de tours (durée limite en option). */
export const OPEN_DISCUSSION = "open";

/** Durées limites d'une discussion (0 : aucune). */
export const DURATIONS = [
  { value: "0", label: tr("Sans limite de durée"), s: 0 },
  { value: "900", label: tr("15 min"), s: 900 },
  { value: "3600", label: "1 h", s: 3600 },
  { value: "14400", label: "4 h", s: 14400 },
  { value: "86400", label: "24 h", s: 86400 },
] as const;

/** La durée choisie, en valeur du menu (« custom » si elle n'est pas proposée). */
export function durationOf(s: Pick<RoomSettings, "duration_s"> | undefined): string {
  const d = s?.duration_s ?? 0;
  return DURATIONS.find((x) => x.s === d)?.value ?? "custom";
}

/** Le préréglage qui correspond aux valeurs en vigueur (« custom » si aucun). */
export function discussionOf(s: Pick<RoomSettings, "rounds" | "member_messages" | "open"> | undefined): string {
  if (!s) return "normal";
  if (s.open) return OPEN_DISCUSSION;
  return DISCUSSIONS.find((d) => d.rounds === s.rounds && d.member_messages === s.member_messages)?.value ?? "custom";
}

export type Member = { member_id: string; profile: string; handle: string; display_name?: string };
export type Room = {
  room_id: string;
  name: string;
  members: Member[];
  latest_seq: number;
  updated_at?: string | number;
  revision?: number;
  disbanded_at?: string | number | null;
  /** Réglages appliqués à la session de chaque membre avant son tour (présents dans `groups.state`). */
  settings?: RoomSettings;
  /** Workspace partagé d'où le salon a été créé : les membres y travaillent sur les mêmes fichiers. */
  workspace?: string;
};
export type RoomEvent = {
  seq: number;
  event_id: string;
  kind: string;
  actor: { kind?: string; id?: string };
  payload: Record<string, unknown>;
  created_at?: string | number;
};
export type PendingAction =
  | {
      kind: "approval";
      member_id: string;
      task_id: string;
      execution_generation: number;
      request_id: string;
      approval: { command?: string; description?: string };
    }
  | { kind: "retry"; member_id: string; task_id: string; execution_generation: number };
export type DriverStatus = {
  working: boolean;
  blocked: boolean;
  counts: Record<string, number>;
  pending_actions: PendingAction[];
  member_activity: Array<{ member_id: string }>;
  max_rounds?: number;
};

export type Capabilities = { driver: boolean; seatable_profiles: string[]; max_log_limit: number };

export const capabilities = () => rpc<Capabilities>("groups.capabilities");

export async function listRooms(): Promise<Room[]> {
  const r = await rpc<{ rooms: Room[] }>("groups.list", {});
  return r.rooms;
}

export const createRoom = (name: string, members: Member[]) =>
  rpc<{ room: Room }>("groups.create", { room_id: uid("room"), name, members });

/** Salon créé depuis un workspace partagé : les membres sont l'owner et les membres du workspace. */
export const createRoomFromWorkspace = (name: string, workspace: string, profile: string) =>
  rpc<{ room: Room }>("groups.create", { room_id: uid("room"), name, workspace, profile });

/** Seules les clés envoyées changent ; effet au prochain tour de chaque membre. */
export const setRoomSettings = (room_id: string, patch: { effort?: string; fast?: boolean; approval_mode?: string; rounds?: number; member_messages?: number; open?: boolean; duration_s?: number; kanban_board?: string | null }) =>
  rpc<{ settings: RoomSettings }>("groups.settings", { room_id, ...patch });

export const roomState = (room_id: string) =>
  rpc<{ room: Room; driver_status?: DriverStatus }>("groups.state", { room_id });

export const roomLog = (room_id: string, since_seq: number) =>
  rpc<{ events: RoomEvent[]; latest_seq: number; has_more: boolean }>("groups.log", {
    room_id,
    since_seq,
    limit: 200,
  });

export const sendToRoom = (room_id: string, text: string) =>
  rpc("groups.send", { room_id, event_id: uid("msg"), payload: { text, thread_id: "main" } });

export const stopRoom = (room_id: string) => rpc<{ cancelled?: unknown }>("groups.stop", { room_id, cancel_id: uid("stop") });

export const renameRoom = (room_id: string, name: string) =>
  rpc("groups.rename", { room_id, event_id: uid("ren"), name });

export const disbandRoom = (room_id: string) => rpc("groups.disband", { room_id });

export const approveRoom = (room_id: string, a: Extract<PendingAction, { kind: "approval" }>, choice: "once" | "deny") =>
  rpc("groups.approve", {
    room_id,
    member_id: a.member_id,
    task_id: a.task_id,
    execution_generation: a.execution_generation,
    request_id: a.request_id,
    choice,
  });

export const retryRoom = (room_id: string, a: Extract<PendingAction, { kind: "retry" }>) =>
  rpc("groups.retry", {
    room_id,
    task_id: a.task_id,
    member_id: a.member_id,
    execution_generation: a.execution_generation,
  });

/** Discussion arrêtée à son plafond : le dernier évènement de la discussion est `room.activity` `bounded`,
 * sans arrêt ni message plus récent du même fil depuis (même règle que le serveur, qui refuse sinon). */
export function pausedDiscussion(events: RoomEvent[]): { discussionId: string; grant: number; byDuration: boolean } | null {
  let found: { discussionId: string; grant: number; byDuration: boolean } | null = null;
  for (const e of events) {
    if (e.kind !== "room.activity" || e.payload.status !== "bounded") continue;
    const discussionId = String(e.payload.discussion_event_id ?? "");
    const thread = String(e.payload.thread_id ?? "");
    const source = events.find((x) => x.event_id === discussionId);
    const closed = events.some(
      (x) =>
        x.seq > (source?.seq ?? e.seq) &&
        (x.kind === "room.stop_requested" ||
          (x.kind === "message.user" && x.event_id !== discussionId && String(x.payload.thread_id ?? "") === thread)),
    );
    const later = events.some((x) => x.seq > e.seq && x.kind === "room.continued" && x.payload.discussion_event_id === discussionId);
    if (closed || later) continue;
    const grants = events.filter((x) => x.kind === "room.continued" && x.payload.discussion_event_id === discussionId).length;
    found = { discussionId, grant: grants + 1, byDuration: e.payload.reason === "duration" };
  }
  return found && found.grant <= 5 ? found : null;
}

export const continueRoom = (room_id: string, discussion_event_id: string) =>
  rpc("groups.continue", { room_id, discussion_event_id });

/** Ce que le fil affiche : les messages et les tours en échec ou annulés (le reste est de la comptabilité). */
export type Line =
  | { seq: number; kind: "user"; who: string; text: string; trigger?: string }
  | { seq: number; kind: "member"; memberId: string; text: string }
  | { seq: number; kind: "note"; level: "error" | "info"; memberId?: string; text: string };

export function linesOf(events: RoomEvent[]): Line[] {
  const out: Line[] = [];
  for (const e of events) {
    const p = e.payload;
    const text = typeof p.text === "string" ? p.text : "";
    const memberId = typeof p.member_id === "string" ? p.member_id : undefined;
    switch (e.kind) {
      case "message.user":
        out.push({ seq: e.seq, kind: "user", who: e.actor.id ?? "vous", text, trigger: typeof p.trigger === "string" ? p.trigger : undefined });
        break;
      case "message.member":
        if (memberId) out.push({ seq: e.seq, kind: "member", memberId, text });
        break;
      case "turn.failed":
        out.push({ seq: e.seq, kind: "note", level: "error", memberId, text: String(p.error ?? tr("le tour a échoué")) });
        break;
      case "turn.cancelled":
        if (p.reason !== "superseded_by_newer_user_event")
          out.push({ seq: e.seq, kind: "note", level: "info", memberId, text: tr("tour annulé ({0})", String(p.reason ?? "")) });
        break;
      case "room.renamed":
        out.push({ seq: e.seq, kind: "note", level: "info", text: tr("salon renommé : {0}", String(p.name ?? "")) });
        break;
      case "room.stop_requested":
        out.push({ seq: e.seq, kind: "note", level: "info", text: tr("arrêt demandé") });
        break;
      case "room.activity":
        if (p.status === "bounded")
          out.push({ seq: e.seq, kind: "note", level: "info", text: p.reason === "duration" ? tr("la discussion a atteint sa durée limite") : tr("la discussion a atteint son plafond") });
        break;
    }
  }
  return out;
}

/** Handle proposé pour un profil : son nom, réduit aux caractères admis. */
export function handleFor(profile: string): string {
  const h = agentName(profile).toLowerCase().replace(/[^a-z0-9._-]/g, "-").replace(/^[^a-z0-9]+/, "");
  return h || "bot";
}

/** D'où vient un message automatique : `cron:<tâche>` ou `kanban:<tableau>`. */
export function triggerLabel(trigger: string): string {
  const i = trigger.indexOf(":");
  const kind = i < 0 ? trigger : trigger.slice(0, i);
  const name = i < 0 ? "" : trigger.slice(i + 1);
  if (kind === "cron") return tr("Tâche planifiée « {0} »", name);
  if (kind === "kanban") return tr("Kanban « {0} »", name);
  return trigger;
}

/** Les événements pas encore affichés : deux lectures lancées du même point rendent les mêmes. */
export const unseen = (events: RoomEvent[], after: number): RoomEvent[] => events.filter((e) => e.seq > after);
