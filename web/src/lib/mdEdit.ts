// Les gestes de mise en forme de l'éditeur Markdown du Studio, sur un texte et une sélection : des fonctions pures
// (texte, début, fin) → nouveau texte et nouvelle sélection. Aucun DOM, donc testables.

export type Edit = { text: string; start: number; end: number };

/** Entoure la sélection (ou `placeholder` si elle est vide) ; un second appel sur le même texte retire les marques. */
export function wrap(text: string, start: number, end: number, before: string, after = before, placeholder = ""): Edit {
  const sel = text.slice(start, end);
  const around = text.slice(Math.max(0, start - before.length), start) === before && text.slice(end, end + after.length) === after;
  if (around && sel !== "") {
    return {
      text: text.slice(0, start - before.length) + sel + text.slice(end + after.length),
      start: start - before.length,
      end: end - before.length,
    };
  }
  const inner = sel || placeholder;
  const out = text.slice(0, start) + before + inner + after + text.slice(end);
  return { text: out, start: start + before.length, end: start + before.length + inner.length };
}

/** Début de la ligne qui contient `pos` et fin de celle qui contient `pos2`. */
function lineSpan(text: string, a: number, b: number): [number, number] {
  const s = text.lastIndexOf("\n", a - 1) + 1;
  const nl = text.indexOf("\n", b);
  return [s, nl === -1 ? text.length : nl];
}

/** Préfixe chaque ligne touchée par la sélection (`- `, `> `, `# `…) ; si toutes l'ont déjà, le retire. */
export function prefixLines(text: string, start: number, end: number, prefix: string): Edit {
  const [s, e] = lineSpan(text, start, end);
  const lines = text.slice(s, e).split("\n");
  const all = lines.every((l) => l.startsWith(prefix));
  const next = lines.map((l) => (all ? l.slice(prefix.length) : prefix + l));
  const block = next.join("\n");
  const delta = block.length - (e - s);
  return { text: text.slice(0, s) + block + text.slice(e), start: s, end: e + delta };
}

/** Liste numérotée : `1. `, `2. `… ; si toutes les lignes le sont déjà, retire la numérotation. */
export function numberLines(text: string, start: number, end: number): Edit {
  const [s, e] = lineSpan(text, start, end);
  const lines = text.slice(s, e).split("\n");
  const re = /^\d+\. /;
  const all = lines.every((l) => re.test(l));
  const next = lines.map((l, i) => (all ? l.replace(re, "") : `${i + 1}. ${l}`));
  const block = next.join("\n");
  return { text: text.slice(0, s) + block + text.slice(e), start: s, end: e + block.length - (e - s) };
}

/** Titre de niveau `level` sur la ligne courante (le même niveau une seconde fois le retire). */
export function heading(text: string, start: number, level: number): Edit {
  const [s, e] = lineSpan(text, start, start);
  const line = text.slice(s, e);
  const m = /^(#{1,6}) /.exec(line);
  const mark = "#".repeat(level) + " ";
  const body = m ? line.slice(m[0].length) : line;
  const next = m && m[1]?.length === level ? body : mark + body;
  return { text: text.slice(0, s) + next + text.slice(e), start: s + next.length, end: s + next.length };
}

/** Lien Markdown : la sélection devient le texte, l'adresse est à saisir. */
export function link(text: string, start: number, end: number): Edit {
  const sel = text.slice(start, end) || "texte";
  const out = text.slice(0, start) + `[${sel}](https://)` + text.slice(end);
  const urlStart = start + sel.length + 3;
  return { text: out, start: urlStart, end: urlStart + "https://".length };
}

/** Bloc de code délimité par trois accents graves. */
export function codeBlock(text: string, start: number, end: number): Edit {
  const sel = text.slice(start, end);
  const out = text.slice(0, start) + "```\n" + sel + "\n```" + text.slice(end);
  return { text: out, start: start + 4, end: start + 4 + sel.length };
}
