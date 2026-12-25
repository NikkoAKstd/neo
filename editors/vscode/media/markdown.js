// The Markdown of the answers, as DOM nodes: nothing of the model is ever read as HTML.
(function (root) {
  "use strict";

  const INLINE =
    /(`+)([\s\S]+?)\1(?!`)|\*\*([\s\S]+?)\*\*|__([\s\S]+?)__|(?<![\w*])\*(?!\s)([^*\n]+?)\*(?![\w*])|(?<!\w)_(?!\s)([^_\n]+?)_(?!\w)|~~([\s\S]+?)~~|\[([^\]\n]+)\]\(([^)\s]+)\)|(https?:\/\/[^\s<>)\]]*[^\s<>)\].,;:!?'"])/g;

  function el(doc, tag, text) {
    const e = doc.createElement(tag);
    if (text !== undefined) e.textContent = text;
    return e;
  }

  function link(doc, label, href) {
    const web = /^https?:\/\//.test(href);
    // Any other scheme stays a text; a path of the project opens in the editor.
    if (!web && /^[a-z][a-z0-9+.-]*:/i.test(href)) return doc.createTextNode(label);
    const a = el(doc, "a", label);
    a.href = "#";
    a.title = href;
    a.dataset[web ? "href" : "path"] = href;
    return a;
  }

  function inline(doc, into, text) {
    let from = 0;
    for (const m of text.matchAll(INLINE)) {
      into.append(text.slice(from, m.index));
      from = m.index + m[0].length;
      if (m[1]) into.append(el(doc, "code", m[2].replace(/^ (.+) $/s, "$1")));
      else if (m[8]) into.append(link(doc, m[8], m[9]));
      else if (m[10]) into.append(link(doc, m[10], m[10]));
      else {
        const [tag, body] = m[3] || m[4] ? ["strong", m[3] || m[4]] : m[7] ? ["del", m[7]] : ["em", m[5] || m[6]];
        inline(doc, into.appendChild(doc.createElement(tag)), body);
      }
    }
    into.append(text.slice(from));
    return into;
  }

  const FENCE = /^(\s*)(`{3,}|~{3,})\s*([^\s`]*)/;
  const ITEM = /^(\s*)([-*+]|\d+[.)])\s+(.*)$/;
  const RULE = /^\s*([-*_])(\s*\1){2,}\s*$/;
  const cells = (l) => l.trim().replace(/^\||\|$/g, "").split(/(?<!\\)\|/).map((c) => c.trim().replaceAll("\\|", "|"));

  function table(doc, rows) {
    const t = el(doc, "table");
    rows.forEach((r, i) => {
      const tr = t.appendChild(el(doc, "tr"));
      for (const c of cells(r)) inline(doc, tr.appendChild(el(doc, i ? "td" : "th")), c);
    });
    return t;
  }

  /** The items of one list, and the lists inside them. */
  function list(doc, lines) {
    const first = ITEM.exec(lines[0]);
    const ordered = /\d/.test(first[2]);
    const out = el(doc, ordered ? "ol" : "ul");
    if (ordered) out.start = parseInt(first[2], 10);
    const base = first[1].length;
    let item = [];
    const flush = () => {
      if (!item.length) return;
      const li = out.appendChild(el(doc, "li"));
      const [head, ...rest] = item;
      const deep = rest.findIndex((l) => ITEM.test(l) || FENCE.test(l));
      const text = [head, ...(deep < 0 ? rest : rest.slice(0, deep))].map((l) => l.trim()).join("\n");
      const box = /^\[([ xX])\]\s+/.exec(text);
      if (box) li.append(box[1] === " " ? "☐ " : "☑ ");
      inline(doc, li, box ? text.slice(box[0].length) : text);
      if (deep >= 0) li.append(render(doc, dedent(rest.slice(deep))));
    };
    for (const l of lines) {
      const m = ITEM.exec(l);
      if (m && m[1].length <= base + 1) {
        flush();
        item = [m[3]];
      } else item.push(l);
    }
    flush();
    return out;
  }

  function dedent(lines) {
    const by = Math.min(...lines.filter((l) => l.trim()).map((l) => l.length - l.trimStart().length));
    return lines.map((l) => l.slice(by)).join("\n");
  }

  function render(doc, text) {
    const out = doc.createDocumentFragment();
    const lines = text.replaceAll("\r\n", "\n").split("\n");
    let para = [];
    const flush = () => {
      if (para.length) inline(doc, out.appendChild(el(doc, "p")), para.join("\n"));
      para = [];
    };
    for (let i = 0; i < lines.length; i++) {
      const l = lines[i];
      const fence = FENCE.exec(l);
      if (fence) {
        flush();
        const body = [];
        const end = new RegExp(`^\\s*${fence[2][0]}{${fence[2].length},}\\s*$`);
        for (i++; i < lines.length && !end.test(lines[i]); i++) body.push(lines[i].slice(0, fence[1].length).trim() + lines[i].slice(fence[1].length));
        const pre = out.appendChild(el(doc, "pre"));
        pre.append(el(doc, "code", body.join("\n")));
        if (fence[3]) pre.dataset.lang = fence[3];
        continue;
      }
      const head = /^(#{1,6})\s+(.*?)\s*#*$/.exec(l);
      if (head) {
        flush();
        inline(doc, out.appendChild(el(doc, `h${Math.min(head[1].length + 1, 6)}`)), head[2]);
      } else if (RULE.test(l)) {
        flush();
        out.append(el(doc, "hr"));
      } else if (/^\s*>/.test(l)) {
        flush();
        const quote = [];
        for (; i < lines.length && /^\s*>/.test(lines[i]); i++) quote.push(lines[i].replace(/^\s*> ?/, ""));
        i--;
        out.appendChild(el(doc, "blockquote")).append(render(doc, quote.join("\n")));
      } else if (l.includes("|") && /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/.test(lines[i + 1] ?? "") && lines[i + 1].includes("-")) {
        flush();
        const rows = [l];
        for (i += 2; i < lines.length && lines[i].includes("|"); i++) rows.push(lines[i]);
        i--;
        out.append(table(doc, rows));
      } else if (ITEM.test(l) && (!para.length || !/\d/.test(ITEM.exec(l)[2]))) {
        flush();
        const items = [l];
        const deep = l.length - l.trimStart().length;
        for (i++; i < lines.length; i++) {
          const next = lines[i];
          const goes = ITEM.test(next) || /^\s{2,}\S/.test(next) ||
            (!next.trim() && (/^\s{2,}\S/.test(lines[i + 1] ?? "") || ITEM.test(lines[i + 1] ?? "")));
          if (!goes || (next.trim() && next.length - next.trimStart().length < deep)) break;
          if (next.trim()) items.push(next);
        }
        i--;
        out.append(list(doc, items));
      } else if (!l.trim()) flush();
      else para.push(l);
    }
    flush();
    return out;
  }

  root.neoMarkdown = render;
  if (typeof module !== "undefined") module.exports = render;
})(globalThis);
