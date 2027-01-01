// What administrators read of the ratings (`GET /api/ratings`): counts per agent and model, no conversation, no name.
import { apiJson } from "./api";

export type RatingTotal = { agent: string; model: string; count: number; good: number };
export const ratingTotals = async () => (await apiJson<{ ratings: RatingTotal[] }>("/api/ratings")).ratings;

/** Below this many ratings, a share says more about the few who rated than about the answers. */
export const MIN_RATINGS = 5;

/** The share of good answers, in percent; `null` when there are too few to say. */
export const goodShare = (t: Pick<RatingTotal, "count" | "good">): number | null => (t.count < MIN_RATINGS ? null : Math.round((t.good / t.count) * 100));

/** Downloads each rating, without person, conversation or comment. */
export async function exportRatings(): Promise<void> {
  const data = await apiJson<{ ratings: unknown[] }>("/api/ratings/export");
  const url = URL.createObjectURL(new Blob([JSON.stringify(data.ratings, null, 2)], { type: "application/json" }));
  const a = document.createElement("a");
  a.href = url;
  a.download = "neo-ratings.json";
  a.click();
  URL.revokeObjectURL(url);
}
