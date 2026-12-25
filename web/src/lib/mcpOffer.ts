import { tr } from "@/lib/i18n";

const kb = (n: number) => `${Math.max(1, Math.round(n / 1024))}`;

/**
 * Pourquoi un serveur activé ne donne AUCUN outil aux nouvelles conversations (`left_out` de `GET /api/mcp/servers`).
 * Sans cela, « 30 sur 30 activés » s'affichait pendant que l'agent n'en voyait aucun.
 */
export function leftOutText(code: string | null | undefined): string | null {
  if (!code) return null;
  if (code === "untested") return tr("Jamais testé : cliquez sur « Tester » pour que les conversations reçoivent ses outils.");
  if (code === "stale") return tr("Sa configuration a changé depuis le dernier test : cliquez sur « Tester » pour rafraîchir ses outils.");
  if (code.startsWith("health:")) return tr("Le serveur est {0} : ses outils sont écartés des nouvelles conversations tant qu'il ne répond pas.", code.slice(7));
  if (code.startsWith("budget:")) {
    const [, size, left] = code.split(":");
    return tr(
      "Ses outils pèsent {0} Ko pour {1} Ko de place restante par conversation : aucun n'est proposé. Décochez des outils (« Outils ») ou relevez mcp.max_schema_bytes_per_session dans config.yaml (jusqu'à 64 Ko).",
      kb(Number(size)),
      kb(Number(left)),
    );
  }
  return null;
}
