import { MCP_ICONS } from "@/lib/mcpIcons";

/** Icône de marque d'un connecteur MCP ; à défaut, une pastille avec l'initiale du nom. */
export function McpIcon({ icon, name, size = 32 }: { icon?: string; name: string; size?: number }) {
  const g = icon ? MCP_ICONS[icon] : undefined;
  const box = { width: size, height: size } as const;
  if (!g) return <span className="mcp-icon fallback" style={box} aria-hidden="true">{name.trim().charAt(0).toUpperCase()}</span>;
  return (
    <span className="mcp-icon" style={box} aria-hidden="true">
      <svg viewBox="0 0 24 24" width={size * 0.62} height={size * 0.62} fill={`#${g.hex}`}><path d={g.d} /></svg>
    </span>
  );
}
