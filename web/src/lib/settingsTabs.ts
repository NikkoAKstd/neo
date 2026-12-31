import { tr } from "@/lib/i18n";

/** Les onglets de Réglages (identifiant de `?tab=` et libellé) : partagés avec la palette Ctrl K, sans leurs vues. */
export const SETTINGS_TABS = [
  { id: "models", label: tr("Modèles") },
  { id: "profiles", label: tr("Agents") },
  { id: "skills", label: tr("Skills") },
  { id: "mcp", label: "MCP" },
  { id: "integrations", label: tr("Intégrations") },
  { id: "shares", label: tr("Partage") },
  { id: "plugins", label: tr("Plugins") },
  { id: "config", label: tr("Configuration") },
  { id: "analytics", label: tr("Usage") },
  { id: "system", label: tr("Système") },
  { id: "organization", label: tr("Organisation") },
  { id: "appearance", label: tr("Apparence") },
] as const;
