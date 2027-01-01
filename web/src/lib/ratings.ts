"use client";

import { useCallback, useEffect, useState } from "react";
import { apiJson } from "./api";

/** Why an answer was bad, as the server names it. */
export const REASONS = ["wrong", "incomplete", "too_long", "not_asked"] as const;
export type Reason = (typeof REASONS)[number];
export type Rating = { good: boolean; reason?: Reason | null; comment?: string | null };

const base = (session: string) => `/api/sessions/${encodeURIComponent(session)}/ratings`;

/** What the person rated in the conversation, by message, and the way to change it (`null` takes it back). */
export function useRatings(session: string | null, connected: boolean): [Map<number, Rating>, (message: number, rating: Rating | null) => Promise<void>] {
  const [ratings, setRatings] = useState<Map<number, Rating>>(new Map());
  useEffect(() => {
    setRatings(new Map());
    if (!session || !connected) return;
    let live = true;
    apiJson<{ ratings: Array<Rating & { message_id: number }> }>(base(session))
      .then((r) => live && setRatings(new Map(r.ratings.map((x) => [x.message_id, { good: x.good, reason: x.reason, comment: x.comment }]))))
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [session, connected]);
  const rate = useCallback(
    async (message: number, rating: Rating | null) => {
      if (!session) return;
      await apiJson(`${base(session)}/${message}`, rating ? { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify(rating) } : { method: "DELETE" });
      setRatings((m) => {
        const next = new Map(m);
        if (rating) next.set(message, rating);
        else next.delete(message);
        return next;
      });
    },
    [session],
  );
  return [ratings, rate];
}
