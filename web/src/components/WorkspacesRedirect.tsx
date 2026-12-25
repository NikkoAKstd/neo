"use client";

import { tr } from "@/lib/i18n";
import { useEffect } from "react";
import { useRouter } from "next/navigation";
import { WORKSPACE_PICK_KEY, wsId } from "@/lib/workspaces";

/** `/workspaces/` (liens enregistrés, anciennes adresses) : renvoie vers l'espace demandé dans la page Projets. */
export function WorkspacesRedirect() {
  const router = useRouter();
  useEffect(() => {
    let name = new URLSearchParams(window.location.search).get("id") ?? "";
    try {
      name = sessionStorage.getItem(WORKSPACE_PICK_KEY) || name;
      sessionStorage.removeItem(WORKSPACE_PICK_KEY);
    } catch {
      /* sans mémoire : l'adresse seule */
    }
    router.replace(name ? `/projects/?id=${encodeURIComponent(wsId(name))}` : "/projects/");
  }, [router]);
  return <p className="muted pad">{tr("Les espaces partagés sont dans la page Projets…")}</p>;
}
