"use client";

import { useEffect, useState } from "react";
import { modelOptions, type ModelDetail } from "./settings";

/** Fiche du modèle d'une conversation (niveaux d'effort, contexte, prix), cherchée par identifiant ou alias. */
export function useModelDetail(model: string, profile?: string): ModelDetail | null {
  const [all, setAll] = useState<ModelDetail[]>([]);
  useEffect(() => {
    let live = true;
    modelOptions(profile)
      .then((r) => live && setAll(r.providers.flatMap((p) => p.model_details ?? [])))
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [profile, model]);
  return all.find((d) => d.id === model || d.alias === model) ?? null;
}
