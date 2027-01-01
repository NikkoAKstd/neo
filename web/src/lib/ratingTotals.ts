// What administrators read of the ratings (`GET /api/ratings`): counts per agent and model, no conversation, no name.
import { apiJson } from "./api";

export type RatingTotal = { agent: string; model: string; count: number; good: number };
export const ratingTotals = async () => (await apiJson<{ ratings: RatingTotal[] }>("/api/ratings")).ratings;

/** Below this many ratings, a share says more about the few who rated than about the answers. */
export const MIN_RATINGS = 5;

/** The share of good answers, in percent; `null` when there are too few to say. */
export const goodShare = (t: Pick<RatingTotal, "count" | "good">): number | null => (t.count < MIN_RATINGS ? null : Math.round((t.good / t.count) * 100));
