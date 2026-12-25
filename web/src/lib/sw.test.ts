import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { expect, test, vi } from "vitest";

type Shown = { title: string; options: { body: string; actions?: { action: string }[]; data: Record<string, string>; tag: string } };

/** `public/sw.js` dans un faux navigateur : ce qu'il montre, ce qu'il demande au serveur, ce qu'il ouvre. */
function worker(reply: (url: string, init: RequestInit) => { ok: boolean; body?: unknown }) {
  const on: Record<string, (e: unknown) => void> = {};
  const shown: Shown[] = [];
  const asked: { url: string; init: RequestInit }[] = [];
  const openWindow = vi.fn();
  const self = {
    location: { href: "https://neo.test/sw.js", origin: "https://neo.test" },
    addEventListener: (n: string, f: (e: unknown) => void) => (on[n] = f),
    registration: { showNotification: async (title: string, options: Shown["options"]) => void shown.push({ title, options }) },
    clients: { matchAll: async () => [], openWindow },
  };
  const fetch = async (url: string, init: RequestInit) => {
    asked.push({ url, init });
    const r = reply(url, init);
    return { ok: r.ok, status: r.ok ? 200 : 500, json: async () => r.body };
  };
  runInNewContext(readFileSync("public/sw.js", "utf8"), { self, fetch, URL });
  const fire = async (name: string, e: Record<string, unknown>) => {
    let wait: unknown;
    on[name]!({ ...e, waitUntil: (p: unknown) => (wait = p) });
    await wait;
  };
  const push = (d: unknown) => fire("push", { data: { json: () => d } });
  const click = (action: string) => {
    const n = shown.at(-1)!;
    return fire("notificationclick", { action, notification: { close: () => undefined, data: n.options.data, tag: n.options.tag } });
  };
  return { shown, asked, openWindow, push, click };
}

const card = { title: "Neo · Approbation requise", body: "ls", tag: "neo-s1", session: "s1", kind: "approval", request: "r1", lang: "fr", actions: [{ action: "once", title: "Autoriser une fois" }, { action: "deny", title: "Refuser" }] };
const server = (resolved: number) => (url: string) => ({ ok: true, body: url === "/auth/web/session" ? { access_token: "jeton" } : { resolved } });

test("un bouton répond à la demande sans ouvrir Neo", async () => {
  const w = worker(server(1));
  await w.push(card);
  expect(w.shown[0]!.options.actions).toHaveLength(2);
  await w.click("once");
  expect(w.asked.map((a) => a.url)).toEqual(["/auth/web/session", "/api/sessions/s1/approval"]);
  expect(JSON.parse(w.asked[1]!.init.body as string)).toEqual({ request_id: "r1", choice: "once" });
  expect((w.asked[1]!.init.headers as Record<string, string>).Authorization).toBe("Bearer jeton");
  expect(w.openWindow).not.toHaveBeenCalled();
  expect(w.shown).toHaveLength(1);
});

test("une demande déjà réglée ou un serveur injoignable se dit", async () => {
  const late = worker(server(0));
  await late.push(card);
  await late.click("deny");
  expect(late.shown.at(-1)!.options.body).toBe("Cette demande n'attend plus de réponse.");
  const down = worker(() => ({ ok: false }));
  await down.push({ ...card, lang: "en" });
  await down.click("once");
  expect(down.shown.at(-1)!.options.body).toBe("Answer not sent. Tap to open Neo.");
  expect(down.asked).toHaveLength(1);
});

test("toucher la notification ouvre la conversation, sans répondre", async () => {
  const w = worker(server(1));
  await w.push(card);
  await w.click("");
  expect(w.asked).toHaveLength(0);
  expect(w.openWindow).toHaveBeenCalledWith("/?resume=s1");
});

/** Le même service worker, enregistré ou non pour la lecture hors connexion. */
function reader(query: string, net: () => Promise<Response>, kept: Record<string, string>) {
  const on: Record<string, (e: unknown) => void> = {};
  const origin = "https://neo.test";
  const self = { location: { href: `${origin}/sw.js${query}`, origin }, addEventListener: (n: string, f: (e: unknown) => void) => (on[n] = f) };
  const match = async (r: string | { url: string }) => {
    const text = kept[typeof r === "string" ? r : new URL(r.url).pathname];
    return text === undefined ? undefined : new Response(text);
  };
  const Redirect = { redirect: (url: string) => ({ to: url }) };
  runInNewContext(readFileSync("public/sw.js", "utf8"), { self, fetch: net, URL, Response: Redirect, AbortController, setTimeout, clearTimeout, caches: { open: async () => ({ match }) } });
  return async (path: string, mode = "navigate", method = "GET") => {
    let out: Promise<unknown> | undefined;
    on.fetch?.({ request: { url: path.startsWith("http") ? path : origin + path, mode, method }, respondWith: (p: Promise<unknown>) => (out = p) });
    const r = await out;
    return r instanceof Response ? r.text() : (r as { to: string } | undefined);
  };
}
const down = () => Promise.reject(new Error("réseau"));

test("sans la lecture hors connexion, le réseau n'est pas touché", async () => {
  expect(await reader("", down, { "/offline/": "copie" })("/projects/")).toBeUndefined();
});

test("serveur absent : la page de lecture, qui sait où revenir", async () => {
  const ask = reader("?offline=1", down, { "/offline/": "copie", "/_next/static/a.js": "script" });
  expect(await ask("/projects/?id=1")).toEqual({ to: "/offline/?from=%2Fprojects%2F%3Fid%3D1" });
  expect(await ask("/offline/?from=x")).toBe("copie");
  expect(await ask("/_next/static/a.js", "no-cors")).toBe("script");
  const stopped = reader("?offline=1", async () => new Response("relais", { status: 502 }), { "/offline/": "copie" });
  expect(await stopped("/offline/")).toBe("copie");
});

test("serveur présent : sa page, et jamais l'API ni un autre site", async () => {
  const ask = reader("?offline=1", async () => new Response("serveur"), { "/offline/": "copie" });
  expect(await ask("/projects/")).toBe("serveur");
  expect(await ask("/offline/")).toBe("serveur");
  expect(await ask("/api/sessions", "cors")).toBeUndefined();
  expect(await ask("/auth/web/session", "cors", "POST")).toBeUndefined();
  expect(await ask("https://ailleurs.test/fonts/x")).toBeUndefined();
  await expect(reader("?offline=1", down, {})("/")).rejects.toThrow("réseau");
});
