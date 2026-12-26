"use client";

import { usePathname, useRouter } from "next/navigation";
import type { LiveSession } from "./live";
import { errorText } from "./rpc";
import { announceNav } from "./urlSelection";
import { useConv } from "./useConversation";

/** Ouvre une conversation depuis n'importe quelle page. */
export function useOpenSession(): (s: LiveSession) => void {
  const conv = useConv();
  const router = useRouter();
  const path = usePathname() ?? "/";
  return (s) => {
    // La conversation d'Oracle a sa page (elle n'est pas dans la liste du chat).
    if (s.source === "oracle") return router.push("/oracle/");
    // Un membre de salon travaille dans une conversation cachée : on lui répond dans le salon.
    if (s.room) {
      const href = `/rooms/?id=${encodeURIComponent(s.room.id)}`;
      router.push(href);
      return announceNav(href);
    }
    if (conv.getState().storedId !== s.id) void conv.resume(s.id, s.title).catch((e) => conv.note(errorText(e), "error"));
    if (path !== "/") router.push("/");
  };
}
