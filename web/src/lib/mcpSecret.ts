/** Le nom de la variable du secret d'un client OAuth : celui saisi, sinon un nom tiré du serveur dès qu'un secret est tapé. */
export function secretVarFor(server: string, name: string, secret: string): string | null {
  if (name.trim()) return name.trim();
  if (!secret.trim()) return null;
  return `MCP_${server.toUpperCase().replace(/[^A-Z0-9]+/g, "_")}_CLIENT_SECRET`;
}
