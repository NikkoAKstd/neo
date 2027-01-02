"use client";

import { useEffect, useState } from "react";
import { apiJson } from "./api";
import type { Item } from "./conversation";
import { tr } from "./i18n";

// Ce que l'interface montre du raisonnement du modèle. Le serveur donne le défaut (`interface.reasoning`), chaque
// navigateur peut choisir autrement.

export type Reasoning = "hidden" | "collapsed" | "shown";
export type ReasoningPref = Reasoning | "server";
export const REASONING_KEY = "neo.reasoning";
export const REASONING_EVENT = "neo:reasoning";
export const REASONINGS: Array<{ id: Reasoning; label: string; hint: string }> = [
  { id: "hidden", label: tr("Masqué"), hint: tr("Seulement le temps de réflexion, pendant l'attente") },
  { id: "collapsed", label: tr("Replié"), hint: tr("Une ligne à ouvrir au-dessus de la réponse") },
  { id: "shown", label: tr("Affiché"), hint: tr("Ouvert pendant que le modèle réfléchit, replié ensuite") },
];

const isMode = (v: unknown): v is Reasoning => v === "hidden" || v === "collapsed" || v === "shown";
export const normalizePref = (v: unknown): ReasoningPref => (isMode(v) ? v : "server");
export const effective = (pref: ReasoningPref, server: unknown): Reasoning => (pref !== "server" ? pref : isMode(server) ? server : "hidden");

// Stockage indisponible : le choix vaut au moins pour cet onglet.
let unsaved: ReasoningPref | null = null;
export function reasoningPref(): ReasoningPref {
  if (unsaved) return unsaved;
  try {
    return normalizePref(localStorage.getItem(REASONING_KEY));
  } catch {
    return "server";
  }
}
export function applyReasoning(p: ReasoningPref): void {
  try {
    if (p === "server") localStorage.removeItem(REASONING_KEY);
    else localStorage.setItem(REASONING_KEY, p);
    unsaved = null;
  } catch {
    unsaved = p;
  }
  window.dispatchEvent(new Event(REASONING_EVENT));
}

type ServerInterface = { reasoning?: string; ratings?: boolean; closed?: string[] };
let asked: Promise<ServerInterface | undefined> | null = null;
/** `GET /api/interface`, asked once. */
export const serverInterface = () =>
  (asked ??= apiJson<ServerInterface>("/api/interface").then(
    (r) => r,
    () => ((asked = null), undefined),
  ));

/** Le choix de ce navigateur, le défaut du serveur et ce qui s'applique. Avant la réponse du serveur : masqué. */
export function useReasoning(): { pref: ReasoningPref; server: Reasoning; mode: Reasoning } {
  const [pref, setPref] = useState<ReasoningPref>("server");
  const [server, setServer] = useState<Reasoning>("hidden");
  useEffect(() => {
    let on = true;
    const read = () => setPref(reasoningPref());
    read();
    void serverInterface().then((v) => on && setServer(effective("server", v?.reasoning)));
    window.addEventListener(REASONING_EVENT, read);
    return () => {
      on = false;
      window.removeEventListener(REASONING_EVENT, read);
    };
  }, []);
  return { pref, server, mode: effective(pref, server) };
}

/** Sans le raisonnement : une étape qui n'a rien d'autre à montrer disparaît, et les outils qu'elle séparait se regroupent. */
export function withoutReasoning(items: Item[]): Item[] {
  return items.flatMap((it) => {
    if (it.kind !== "assistant" || !it.reasoning) return [it];
    return it.text || it.route || it.interrupted ? [{ ...it, reasoning: "" }] : [];
  });
}
