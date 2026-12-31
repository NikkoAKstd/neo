/** Le nom sous lequel un agent est montré. L'agent racine garde l'identifiant `default` (données, API) et s'appelle « neo ». */
export function agentName(id: string, display?: string | null): string {
  return display?.trim() || (id === "default" ? "neo" : id);
}
