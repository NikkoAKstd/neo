import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { parseSync, Visitor } from "vite";
import { describe, expect, it } from "vitest";
import { EN } from "./i18n.en";

/** Identiques dans les deux langues (noms propres, mots communs, sorties de la CLI) : pas de traduction à écrire. */
const SAME = new Set<string>([
  "Neo — CLI",
  "Neo — Oracle",
  "Neo",
  "Effort",
  "Conversations",
  "Code",
  "Version",
  "keep planning",
  "Auto",
  "Message",
  "bot agent",
  "Normal",
  "every 1h",
  "Pause",
  "Ultra",
  "Git…",
  "Git",
  "Oracle",
  "web, urgent",
  "soul.md · {0}",
  "Mentions",
  "{0} (mod {1})",
  "Plan",
  "conversation",
  "msg",
  "@all",
  "Chat",
  "Modes",
  "Neo{0}",
  "rust agent {0} {1}",
  "Workspace:",
  "Effort:",
  "/help",
  "{0} {1}  {2}  {3}  ({4} msg, {5})",
  "yolo",
  "ctx",
  "Usage",
  "Sessions",
  "Notifications",
  "bash",
  "cargo test -p export",
  "Marketplace",
  "Marketplaces",
  "Format",
  "Vision",
  "Provider",
  ")",
  "Images",
  "Compression",
  " · vision",
  "Login",
  "Plugins",
  "mod :",
  "Agents",
  "skill(s)",
  "OpenAI Responses",
  "Anthropic Messages",
  "OAuth",
  "Client ID",
  "= secret",
  "Skill {0}",
  "Hub",
  "version",
  "Vintage",
  "Vignette",
  "Rectangle",
  "Ellipse",
  "Services",
  "Angle",
  "Volume",
  "Kanban",
  "{0} min {1} s",
  "{0} h {1} min",
  "not supported by the web UI",
  "profiles/{0}/memories/{1}",
  " · Neo",
  "source not available",
  "{0}… [truncated]",
  "(invalid item)",
  "(no description)",
  "15 min",
  "Configuration",
]);

function sources(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const p = join(dir, e.name);
    if (e.isDirectory()) return sources(p);
    return /\.tsx?$/.test(e.name) && !/\.test\.|^i18n/.test(e.name) ? [p] : [];
  });
}

/** Les textes passés à `tr("…")`. */
function keys(file: string): string[] {
  const out: string[] = [];
  const { program, errors } = parseSync(file, readFileSync(file, "utf8"));
  if (errors.length) throw new Error(`${file}: ${errors[0]?.message}`);
  new Visitor({
    CallExpression(n) {
      if (n.callee.type !== "Identifier" || n.callee.name !== "tr") return;
      const arg = n.arguments[0];
      if (arg?.type === "Literal" && typeof arg.value === "string") out.push(arg.value);
      if (arg?.type === "TemplateLiteral" && !arg.expressions.length) out.push(arg.quasis[0]?.value.cooked ?? "");
    },
  }).visit(program);
  return out;
}

describe("dictionnaire anglais", () => {
  it("traduit tous les textes de l'interface", () => {
    const missing = sources(join(__dirname, "..")).flatMap(keys).filter((k) => !(k in EN) && !SAME.has(k));
    expect([...new Set(missing)]).toEqual([]);
  });
});
