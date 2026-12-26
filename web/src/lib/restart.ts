// Redémarrer le serveur depuis la WebUI : la demande, puis l'attente de son retour. `waitForServer` prend la sonde en
// paramètre pour être testée (restart.test.ts).

import { apiJson } from "./api";

export const restartServer = () => apiJson<{ ok: boolean; restarting: boolean }>("/api/server/restart", { method: "POST" });

/**
 * Attend que le serveur s'arrête puis revienne : `probe` rend vrai quand il répond. Faux si on ne le voit jamais tomber
 * (`downWithin` ms) ou jamais revenir (`upWithin` ms) : sans superviseur il ne reviendra pas.
 */
export async function waitForServer(
  probe: () => Promise<boolean> = () => apiJson("/api/status").then(() => true, () => false),
  opts: { every?: number; downWithin?: number; upWithin?: number; sleep?: (ms: number) => Promise<void> } = {},
): Promise<boolean> {
  const every = opts.every ?? 1000;
  const sleep = opts.sleep ?? ((ms: number) => new Promise<void>((r) => setTimeout(r, ms)));
  const wait = async (want: boolean, within: number) => {
    for (let t = 0; t <= within; t += every) {
      if ((await probe()) === want) return true;
      await sleep(every);
    }
    return false;
  };
  if (!(await wait(false, opts.downWithin ?? 20_000))) return false;
  return wait(true, opts.upWithin ?? 90_000);
}

export type UpdateRun = { version: string; running: boolean; failed?: string | null };

/**
 * Suit une mise à jour faite par le service root, qui redémarre le serveur au milieu : pendant ce temps `probe` échoue, et
 * c'est normal. Rend `updated` quand la version a changé, `same` si tout s'est arrêté sans rien changer ; lève l'erreur de
 * l'installateur, ou `null` si rien n'aboutit en `within` ms.
 */
export async function followUpdate(
  from: string,
  probe: () => Promise<UpdateRun>,
  opts: { every?: number; within?: number; sleep?: (ms: number) => Promise<void> } = {},
): Promise<"updated" | "same" | null> {
  const every = opts.every ?? 2000;
  const sleep = opts.sleep ?? ((ms: number) => new Promise<void>((r) => setTimeout(r, ms)));
  for (let t = 0; t <= (opts.within ?? 30 * 60_000); t += every) {
    const s = await probe().catch(() => null);
    if (s && !s.running) {
      if (s.failed) throw new Error(s.failed);
      return s.version === from ? "same" : "updated";
    }
    await sleep(every);
  }
  return null;
}
