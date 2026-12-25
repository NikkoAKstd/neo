import { tr } from "@/lib/i18n";
// Coloration syntaxique des blocs de code (highlight.js, cœur + langages choisis : le paquet reste léger).
// La sortie de highlight.js est du HTML déjà échappé : le code n'est jamais interprété.

import hljs from "highlight.js/lib/core";
import bash from "highlight.js/lib/languages/bash";
import c from "highlight.js/lib/languages/c";
import cpp from "highlight.js/lib/languages/cpp";
import csharp from "highlight.js/lib/languages/csharp";
import css from "highlight.js/lib/languages/css";
import diff from "highlight.js/lib/languages/diff";
import dockerfile from "highlight.js/lib/languages/dockerfile";
import go from "highlight.js/lib/languages/go";
import ini from "highlight.js/lib/languages/ini";
import java from "highlight.js/lib/languages/java";
import javascript from "highlight.js/lib/languages/javascript";
import json from "highlight.js/lib/languages/json";
import kotlin from "highlight.js/lib/languages/kotlin";
import markdown from "highlight.js/lib/languages/markdown";
import makefile from "highlight.js/lib/languages/makefile";
import nginx from "highlight.js/lib/languages/nginx";
import php from "highlight.js/lib/languages/php";
import powershell from "highlight.js/lib/languages/powershell";
import python from "highlight.js/lib/languages/python";
import ruby from "highlight.js/lib/languages/ruby";
import rust from "highlight.js/lib/languages/rust";
import shell from "highlight.js/lib/languages/shell";
import sql from "highlight.js/lib/languages/sql";
import swift from "highlight.js/lib/languages/swift";
import typescript from "highlight.js/lib/languages/typescript";
import xml from "highlight.js/lib/languages/xml";
import yaml from "highlight.js/lib/languages/yaml";

// Nom enregistré → affichage. Les alias de highlight.js (rs, py, yml, sh, ts, html, toml…) sont résolus par `getLanguage`.
const LANGS: Array<[string, unknown, string]> = [
  ["bash", bash, "Bash"],
  ["c", c, "C"],
  ["cpp", cpp, "C++"],
  ["csharp", csharp, "C#"],
  ["css", css, "CSS"],
  ["diff", diff, "Diff"],
  ["dockerfile", dockerfile, "Dockerfile"],
  ["go", go, "Go"],
  ["ini", ini, "INI / TOML"],
  ["java", java, "Java"],
  ["javascript", javascript, "JavaScript"],
  ["json", json, "JSON"],
  ["kotlin", kotlin, "Kotlin"],
  ["markdown", markdown, "Markdown"],
  ["makefile", makefile, "Makefile"],
  ["nginx", nginx, "Nginx"],
  ["php", php, "PHP"],
  ["powershell", powershell, "PowerShell"],
  ["python", python, "Python"],
  ["ruby", ruby, "Ruby"],
  ["rust", rust, "Rust"],
  ["shell", shell, "Shell"],
  ["sql", sql, "SQL"],
  ["swift", swift, "Swift"],
  ["typescript", typescript, "TypeScript"],
  ["xml", xml, "HTML / XML"],
  ["yaml", yaml, "YAML"],
];

const TITLES = new Map<string, string>();
for (const [name, def, title] of LANGS) {
  hljs.registerLanguage(name, def as Parameters<typeof hljs.registerLanguage>[1]);
  TITLES.set(name, title);
}
// `toml` n'a pas de grammaire propre : INI en rend l'essentiel (tables, clés, chaînes, commentaires).
hljs.registerAliases(["toml"], { languageName: "ini" });

/** Langage annoncé par la clôture (```rust) : `language-rust` → `rust`. */
export function languageOf(className?: string): string | null {
  const m = /(?:^|\s)language-([^\s]+)/.exec(className ?? "");
  return m?.[1]?.toLowerCase() ?? null;
}

/** Libellé affiché : le nom propre du langage connu, sinon ce que le modèle a écrit. */
export function languageLabel(lang: string | null): string | null {
  if (!lang) return null;
  const known = hljs.getLanguage(lang);
  if (known) {
    const key = known.name ? [...TITLES.keys()].find((k) => hljs.getLanguage(k) === known) : undefined;
    if (key) return TITLES.get(key) ?? lang;
  }
  return lang === "text" || lang === "plaintext" || lang === "txt" ? tr("Texte") : lang;
}

/** HTML coloré, ou `null` quand le langage est inconnu (le bloc reste en texte brut, sans deviner). */
export function highlight(code: string, lang: string | null): string | null {
  if (!lang || !hljs.getLanguage(lang)) return null;
  try {
    return hljs.highlight(code, { language: lang, ignoreIllegals: true }).value;
  } catch {
    return null;
  }
}

const BY_EXT: Record<string, string> = {
  rs: "rust", py: "python", yml: "yaml", yaml: "yaml", json: "json", toml: "ini", ini: "ini", conf: "ini",
  sh: "bash", bash: "bash", zsh: "bash", js: "javascript", mjs: "javascript", cjs: "javascript", jsx: "javascript",
  ts: "typescript", tsx: "typescript", css: "css", html: "xml", htm: "xml", xml: "xml", svg: "xml", sql: "sql",
  go: "go", c: "c", h: "c", cpp: "cpp", cc: "cpp", hpp: "cpp", java: "java", kt: "kotlin", swift: "swift",
  rb: "ruby", php: "php", cs: "csharp", ps1: "powershell", diff: "diff", patch: "diff", mk: "makefile",
};

/** Mode d'affichage d'un fichier d'après son nom : Markdown rendu, code d'un langage connu, ou texte brut. */
export function viewKind(path: string): { kind: "markdown" } | { kind: "code"; lang: string | null } {
  const name = path.split("/").pop()?.toLowerCase() ?? "";
  if (name === "dockerfile") return { kind: "code", lang: "dockerfile" };
  if (name === "makefile") return { kind: "code", lang: "makefile" };
  const ext = name.includes(".") ? name.slice(name.lastIndexOf(".") + 1) : "";
  if (ext === "md" || ext === "markdown") return { kind: "markdown" };
  return { kind: "code", lang: BY_EXT[ext] ?? null };
}

/** Sépare l'en-tête YAML (`---` … `---`) d'un document Markdown (SKILL.md, notes) de son corps. */
export function splitFrontmatter(text: string): { front: string | null; body: string } {
  const m = /^---\r?\n([\s\S]*?)\r?\n---\r?\n?/.exec(text);
  return m ? { front: m[1] ?? "", body: text.slice(m[0].length) } : { front: null, body: text };
}
