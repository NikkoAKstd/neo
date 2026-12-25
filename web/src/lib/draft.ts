// Réglages choisis AVANT le premier message : tant qu'aucune session n'existe, ils restent dans l'état local ;
// à l'ouverture de la session (au premier envoi) ils sont appliqués un à un par `config.set`.
// Fonctions pures (testées dans draft.test.ts).

import type { CodeDraft } from "./code";

export type DraftSettings = {
  /** Mode Code : dépôt, branche et environnement de la future session. */
  code?: CodeDraft;
  /** Profil de la future session (absent : profil par défaut du serveur). */
  profile?: string;
  model?: string;
  /** Effort de raisonnement : "none" | "minimal" … "max" ; vide : automatique. */
  effort?: string;
  /** Mode d'approbation : "manual" | "smart" | "off". */
  approval?: string;
  fast?: boolean;
  planReview?: boolean;
  planMode?: boolean;
  /** L'agent peut disperser le travail entre beaucoup de sous-agents (voir fanOut.ts). */
  fanOut?: boolean;
  /** Projet de la future session : la session s'ouvre dans son dossier (`cwd`). Propre au profil. */
  project?: { id: string; name: string; cwd: string };
  /** Workspace partagé où la session travaillera (nom). Le profil doit en être l'owner ou un membre. */
  workspace?: string;
  /** Le workspace vient du projet choisi (un projet géré) : changer de projet le retire. */
  projectWorkspace?: string;
};

export type DraftCall = { key: "model" | "reasoning_effort" | "approval_mode" | "fast" | "plan_review" | "plan_mode" | "fan_out"; value: string };

/**
 * Les `config.set` à envoyer une fois la session ouverte, dans l'ordre : le modèle d'abord (l'effort et le mode
 * rapide en dépendent). Seuls les réglages réellement choisis partent ; le profil, lui, se passe à `session.create`.
 */
export function draftCalls(d: DraftSettings): DraftCall[] {
  const calls: DraftCall[] = [];
  if (d.model) calls.push({ key: "model", value: d.model });
  if (d.effort) calls.push({ key: "reasoning_effort", value: d.effort });
  if (d.approval) calls.push({ key: "approval_mode", value: d.approval });
  if (d.fast !== undefined) calls.push({ key: "fast", value: d.fast ? "fast" : "normal" });
  if (d.planReview !== undefined) calls.push({ key: "plan_review", value: d.planReview ? "1" : "0" });
  if (d.planMode !== undefined) calls.push({ key: "plan_mode", value: d.planMode ? "on" : "off" });
  if (d.fanOut !== undefined) calls.push({ key: "fan_out", value: d.fanOut ? "on" : "off" });
  return calls;
}

/**
 * Ajoute `patch` au brouillon. Changer de profil efface le modèle choisi (la liste des modèles est celle du
 * profil) ; l'effort et le mode rapide dépendent aussi du modèle, ils sont donc effacés avec lui, et le projet
 * aussi (les projets sont propres à un profil), ainsi que le workspace (l'accès dépend du profil).
 */
export function mergeDraft(d: DraftSettings, patch: DraftSettings): DraftSettings {
  const base = { ...d };
  // `project: undefined` retire explicitement le projet (« Aucun projet »).
  if ("project" in patch && patch.project === undefined) delete base.project;
  // Un projet géré apporte son espace : en changer (ou n'en choisir aucun) le retire, sans toucher à un espace choisi ailleurs.
  if ("project" in patch && d.projectWorkspace && !("workspace" in patch)) delete base.workspace;
  if ("project" in patch) delete base.projectWorkspace;
  if ("profile" in patch && patch.profile !== d.profile) {
    delete base.model;
    delete base.effort;
    delete base.fast;
    delete base.project;
    delete base.workspace;
    // Les environnements sont propres à un agent.
    if (base.code) base.code = { ...base.code, environment: undefined };
  }
  return { ...base, ...patch };
}
