#!/usr/bin/env node
// Codemod : entoure les textes visibles en français de `tr(...)` (voir src/lib/i18n.ts) et écrit la liste
// des clés. Idempotent : un texte déjà dans `tr(...)` n'est pas touché.
//
//   node scripts/i18n-wrap.cjs [--dry] [--keys out.json] [fichiers...]
//
// Ce qui est entouré : le texte JSX, les attributs d'interface (title, placeholder, aria-label, label…), et
// les littéraux qui ressemblent à une phrase dans les contextes d'affichage (ternaires, propriétés `label`,
// `hint`…, `new Error`, `return`, `window.confirm`, `setMsg`…). Jamais : une comparaison, une clé d'objet, un
// `case`, une directive, une classe CSS, un style, le contenu de <code>/<kbd>/<pre>.

const fs = require("fs");
const path = require("path");
const ts = require(path.join(__dirname, "..", "node_modules", "typescript"));

const args = process.argv.slice(2);
const dry = args.includes("--dry");
const ki = args.indexOf("--keys");
const keysOut = ki >= 0 ? args[ki + 1] : null;
let targets = args.filter((a, i) => !a.startsWith("--") && i !== ki + 1);
const root = path.join(__dirname, "..", "src");
if (targets.length === 0) {
  targets = [];
  (function walk(d) {
    for (const f of fs.readdirSync(d)) {
      const p = path.join(d, f);
      if (fs.statSync(p).isDirectory()) walk(p);
      else if (/\.tsx?$/.test(f) && !/\.test\.tsx?$/.test(f) && !/i18n(\.en)?\.ts$/.test(f)) targets.push(p);
    }
  })(root);
}

const UI_ATTRS = new Set([
  "title", "placeholder", "aria-label", "alt", "label", "hint", "tooltip", "description", "emptyText",
  "confirmLabel", "cancelLabel", "text", "heading", "caption", "subtitle", "help", "empty", "what", "note",
  "message", "detail", "summary", "legend", "prompt", "ariaLabel", "name", "lead", "info", "warn", "okLabel",
]);
const NEVER_ATTRS = /^(className|style|id|key|href|src|type|value|defaultValue|role|d|viewBox|fill|stroke|lang|rel|target|htmlFor|accept|autoComplete|pattern|inputMode|path|to|method|data-.*|ref|as|icon|kind|mode|variant|size|tone|width|height|dangerouslySetInnerHTML|code|language|shortcut|keys|hotkey|accessKey|enterKeyHint)$/;
const NEVER_PROPS = /^(className|style|gridTemplateColumns|colorScheme|__html|id|key|href|src|type|value|path|kind|mode|icon|method|url|cmd|command|shortcut|keys|hotkey|lang|language|font|fontFamily|transform|transition|animation|background|border|boxShadow|margin|padding|color|fill|stroke|cron|expr|pattern|regex)$/;
const COMPARE_CALLS = /\.(includes|startsWith|endsWith|indexOf|lastIndexOf|match|test|replace|replaceAll|split|querySelector|querySelectorAll|getItem|setItem|removeItem|getElementById|closest|matches|has|get|set|delete|addEventListener|removeEventListener|dispatchEvent|postMessage|send|call|fetch|json|join|localeCompare|padStart|padEnd)$/;
const SINK_CALLS = /(^|\.)(confirm|prompt|alert|setMsg|setNote|setErr|setError|setStatus|setLog|setInfo|setHint|setNotice|setToast|setMessage|setWarning|say|note|act|onError|flash|toast|notify|announce|setLabel|setTitle|warn|fail|push|setDraft|setReason|setAnswer|setResult|setText|setPhase|cardLines|line|row|setBanner|setFlash|show|status)$/;

const CSSISH = /(color-mix|prefers-|pointer:|\(max-width|\(min-width|\d(px|em|rem|fr|vh|vw|%|ms|s)\b|var\(|rgba?\(|hsla?\(|#[0-9a-f]{3,8}\b|^(auto|none|inherit|solid|dashed|flex|grid|block|inline|center|nowrap|pointer|hidden|absolute|relative|fixed|sticky)(\s|$))/i;

// Jamais traduits : chaînes techniques et noms de langue (qui s'écrivent dans leur propre langue).
const NEVER = /^(neo-|default-src|oklch\(|rotate\(|\[Attached|api-version:|x-[a-z-]+:|useConv |Français$|English$)/;

function looksFrench(s, singleWordOk) {
  const t = s.trim();
  if (t.length < 2) return false;
  if (NEVER.test(t)) return false;
  if (!/[A-Za-zÀ-ÿ]/.test(t)) return false;
  if (CSSISH.test(t)) return false;
  if (/^[a-z0-9_.:\/@*-]+$/.test(t)) return false; // identifiant, chemin, clé
  if (/^(https?:|\/|\.\/|~|--|\$|\{|<|`)/.test(t)) return false;
  if (/^[A-Z0-9_]+$/.test(t)) return false; // CONSTANTE
  if (/\s/.test(t)) return /[a-zà-ÿ]{2}/.test(t);
  // Un seul mot : une majuscule initiale ou un accent (« Envoyer », « Tâches »).
  return singleWordOk && /^[A-ZÀ-Ý«][a-zà-ÿ'’-]+[.…!?]?$/.test(t) || /[à-ÿ]/.test(t) && singleWordOk;
}

const ENTITIES = { nbsp: " ", amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", laquo: "«", raquo: "»", hellip: "…", mdash: "—", ndash: "–", rsquo: "’", lsquo: "‘", middot: "·", rarr: "→", larr: "←", times: "×", deg: "°", eacute: "é" };
function decodeEntities(s) {
  return s.replace(/&(#x[0-9a-f]+|#\d+|[a-z]+);/gi, (m, e) => {
    if (e[0] === "#") return String.fromCodePoint(e[1] === "x" || e[1] === "X" ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10));
    return ENTITIES[e] ?? m;
  });
}

/** Le texte rendu d'un JsxText (règles de JSX) : lignes rognées, lignes vides ôtées, jointes par une espace. */
function jsxRendered(raw) {
  const lines = raw.split(/\r\n|\n|\r/);
  let out = "";
  lines.forEach((line, i) => {
    let l = line.replace(/\t/g, " ");
    if (i !== 0) l = l.replace(/^[ ]+/, "");
    if (i !== lines.length - 1) l = l.replace(/[ ]+$/, "");
    if (l) {
      if (out && i !== 0) out += " ";
      out += l;
    }
  });
  return decodeEntities(out);
}

const SKIP_TAGS = new Set(["code", "kbd", "pre", "CodeBlock", "Kbd", "style", "script"]);

function tagName(el) {
  if (ts.isJsxElement(el)) return el.openingElement.tagName.getText();
  if (ts.isJsxSelfClosingElement(el)) return el.tagName.getText();
  return "";
}

function insideTr(n) {
  for (let p = n.parent; p; p = p.parent) {
    if (ts.isCallExpression(p) && /^(tr|trn)$/.test(p.expression.getText())) return true;
    if (ts.isFunctionLike(p)) return false;
  }
  return false;
}

function attrAncestor(n) {
  for (let p = n.parent; p; p = p.parent) {
    if (ts.isJsxAttribute(p)) return p.name.getText();
    if (ts.isJsxElement(p) || ts.isJsxSelfClosingElement(p) || ts.isFunctionLike(p)) return null;
  }
  return null;
}

function propAncestorName(n) {
  // Le nom de la propriété (ou de l'attribut) le plus proche, à travers ternaires et parenthèses.
  let p = n.parent;
  while (p && (ts.isConditionalExpression(p) || ts.isParenthesizedExpression(p) || ts.isBinaryExpression(p) && p.operatorToken.kind === ts.SyntaxKind.QuestionQuestionToken || ts.isBinaryExpression(p) && p.operatorToken.kind === ts.SyntaxKind.BarBarToken)) p = p.parent;
  if (p && ts.isPropertyAssignment(p)) return p.name.getText().replace(/['"]/g, "");
  return null;
}

function inStyleObject(n) {
  for (let p = n.parent; p; p = p.parent) {
    if (ts.isJsxAttribute(p)) return /^(style|className)$/.test(p.name.getText());
    if (ts.isPropertyAssignment(p) && /^(style|sx|css)$/.test(p.name.getText())) return true;
    if (ts.isFunctionLike(p)) return false;
  }
  return false;
}

function jsStr(s) {
  return JSON.stringify(s);
}

const allKeys = new Map();
let changedFiles = 0;
let total = 0;

for (const file of targets) {
  const src = fs.readFileSync(file, "utf8");
  const sf = ts.createSourceFile(file, src, ts.ScriptTarget.Latest, true, file.endsWith("x") ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
  const edits = [];
  const key = (k) => {
    allKeys.set(k, (allKeys.get(k) ?? new Set()).add(path.relative(root, file)));
  };

  function literalContextOk(n, text, isTemplate) {
    if (insideTr(n)) return false;
    const p = n.parent;
    if (ts.isImportDeclaration(p) || ts.isExportDeclaration(p) || ts.isExpressionStatement(p) || ts.isLiteralTypeNode(p)) return false;
    if (ts.isCaseClause(p) || ts.isElementAccessExpression(p) || ts.isComputedPropertyName(p)) return false;
    if (ts.isPropertyAssignment(p) && p.name === n) return false;
    if (ts.isEnumMember(p)) return false;
    if (ts.isBinaryExpression(p)) {
      const op = p.operatorToken.kind;
      const cmp = [ts.SyntaxKind.EqualsEqualsEqualsToken, ts.SyntaxKind.ExclamationEqualsEqualsToken, ts.SyntaxKind.EqualsEqualsToken, ts.SyntaxKind.ExclamationEqualsToken, ts.SyntaxKind.InKeyword, ts.SyntaxKind.InstanceOfKeyword];
      if (cmp.includes(op)) return false;
    }
    if (ts.isCallExpression(p)) {
      const callee = p.expression.getText();
      if (COMPARE_CALLS.test(callee)) return false;
      if (/^(tr|trn|require|import|t)$/.test(callee)) return false;
    }
    if (inStyleObject(n)) return false;
    const attr = attrAncestor(n);
    if (attr && NEVER_ATTRS.test(attr)) return false;
    const prop = propAncestorName(n);
    if (prop && NEVER_PROPS.test(prop)) return false;
    // Les contextes d'affichage.
    const single = !!(attr && UI_ATTRS.has(attr)) || !!(prop && /label|title|hint|text|desc|help|name|placeholder|msg|message|empty|summary|what|caption|heading|tip|status|go|ask|run/i.test(prop));
    if (!looksFrench(text, single)) return false;
    return true;
  }

  function visit(n) {
    // Texte JSX.
    if (ts.isJsxText(n)) {
      const el = n.parent;
      if (!SKIP_TAGS.has(tagName(el))) {
        const rendered = jsxRendered(n.getFullText());
        const core = rendered.trim();
        if (core && /[A-Za-zÀ-ÿ]{2}/.test(core) && !/^[A-Z0-9_./:-]+$/.test(core)) {
          const lead = /^\s/.test(rendered) ? '{" "}' : "";
          const trail = /\s$/.test(rendered) ? '{" "}' : "";
          // Garder les retours à la ligne autour (mise en page du code), pas leur sens.
          const raw = n.getFullText();
          const before = raw.match(/^\s*/)[0].includes("\n") ? raw.match(/^\s*/)[0] : "";
          const after = raw.match(/\s*$/)[0].includes("\n") ? raw.match(/\s*$/)[0] : "";
          edits.push([n.getFullStart(), n.getEnd(), `${before}${lead}{tr(${jsStr(core)})}${trail}${after}`]);
          key(core);
        }
      }
      return;
    }
    // Attribut JSX à valeur littérale.
    if (ts.isJsxAttribute(n) && n.initializer && ts.isStringLiteral(n.initializer)) {
      const name = n.name.getText();
      const text = n.initializer.text;
      if (!NEVER_ATTRS.test(name) && looksFrench(text, UI_ATTRS.has(name))) {
        edits.push([n.initializer.getStart(), n.initializer.getEnd(), `{tr(${jsStr(text)})}`]);
        key(text);
      }
      return;
    }
    if (ts.isStringLiteral(n) || ts.isNoSubstitutionTemplateLiteral(n)) {
      if (literalContextOk(n, n.text, false)) {
        edits.push([n.getStart(), n.getEnd(), `tr(${jsStr(n.text)})`]);
        key(n.text);
      }
      return;
    }
    if (ts.isTemplateExpression(n)) {
      let fmt = n.head.text;
      const exprs = [];
      n.templateSpans.forEach((s, i) => {
        fmt += `{${i}}` + s.literal.text;
        exprs.push(s.expression.getText());
      });
      const staticText = fmt.replace(/\{\d+\}/g, " ");
      if (!/[{}]/.test(n.head.text + n.templateSpans.map((s) => s.literal.text).join("")) && literalContextOk(n, staticText, true) && /[a-zà-ÿ]{3}/i.test(staticText.replace(/\s+/g, ""))) {
        edits.push([n.getStart(), n.getEnd(), `tr(${jsStr(fmt)}, ${exprs.join(", ")})`]);
        key(fmt);
        return;
      }
    }
    ts.forEachChild(n, visit);
  }
  visit(sf);
  if (edits.length === 0) continue;
  edits.sort((a, b) => b[0] - a[0]);
  // Pas de chevauchement (un parent l'emporte : on ne descend pas sous une modification).
  let out = src;
  let lastStart = Infinity;
  for (const [s, e, r] of edits) {
    if (e > lastStart) continue;
    out = out.slice(0, s) + r + out.slice(e);
    lastStart = s;
  }
  if (!/from "@\/lib\/i18n"/.test(out)) {
    const imp = `import { tr } from "@/lib/i18n";\n`;
    // Après la directive "use client" et les imports.
    const m = out.match(/^(?:\s*(?:"use client"|'use client');?\s*\n)?/);
    const at = m ? m[0].length : 0;
    out = out.slice(0, at) + imp + out.slice(at);
  } else if (!/import \{[^}]*\btr\b[^}]*\} from "@\/lib\/i18n"/.test(out)) {
    out = out.replace(/import \{([^}]*)\} from "@\/lib\/i18n";/, (m, g) => `import {${g.trimEnd()}, tr } from "@/lib/i18n";`);
  }
  total += edits.length;
  changedFiles++;
  if (!dry) fs.writeFileSync(file, out);
}

console.error(`${dry ? "[dry] " : ""}${total} textes dans ${changedFiles} fichiers, ${allKeys.size} clés`);
if (keysOut) {
  const obj = {};
  for (const [k, files] of [...allKeys.entries()].sort()) obj[k] = [...files].join(", ");
  fs.writeFileSync(keysOut, JSON.stringify(obj, null, 1));
}
