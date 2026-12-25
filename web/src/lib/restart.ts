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
