import { expect, it, vi } from "vitest";

const urls: string[] = [];
vi.mock("./api", () => ({
  apiFetch: vi.fn(),
  apiJson: async (u: string) => {
    urls.push(u);
    const q = new URL(u, "http://x").searchParams;
    const [limit, offset, total] = [Number(q.get("limit")), Number(q.get("offset")), 650];
    if (limit > 500) throw new Error("422");
    return { total, sessions: Array.from({ length: Math.max(0, Math.min(limit, total - offset)) }, (_, i) => ({ id: `s${offset + i}` })) };
  },
}));

it("une longue liste se lit par pages, sans dépasser la limite du serveur", async () => {
  const { sessionPage } = await import("./sessions");
  expect((await sessionPage({ limit: 600 })).sessions).toHaveLength(600);
  const all = await sessionPage({ limit: 700 });
  expect(all.sessions).toHaveLength(650);
  expect(all.total).toBe(650);
  urls.length = 0;
  await sessionPage();
  expect(urls).toHaveLength(1);
});
