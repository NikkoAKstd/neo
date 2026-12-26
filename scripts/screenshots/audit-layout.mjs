// Les défauts de mise en page que l'œil voit et que les contrôles d'audit.mjs ne mesurent pas. Exécuté dans la page.
//   · recouvert : un texte ou un contrôle caché par un voisin de la même couche ;
//   · chevauchement : deux textes l'un sur l'autre ;
//   · coupé : un texte rogné sans points de suspension ;
//   · désaligné : dans une même rangée, des contrôles de hauteurs différentes ou mal centrés ; un bord gauche décalé
//     de 1 à 3 px ; une icône qui n'est pas à la hauteur de son texte ;
//   · hors cadre : un contrôle, un texte ou une carte qui sort de la carte bordée qui le contient ;
//   · hors écran : un menu, une fenêtre ou une bulle qui sort de l'écran.
export function layout() {
  const vw = document.documentElement.clientWidth, vh = window.innerHeight;
  const out = { covered: [], overlap: [], cut: [], misaligned: [], outside: [], floating: [] };
  const sel = (el) => {
    const cls = typeof el.className === "string" && el.className.trim() ? "." + el.className.trim().split(/\s+/).slice(0, 2).join(".") : "";
    const label = (el.getAttribute?.("aria-label") || el.textContent || "").trim().replace(/\s+/g, " ").slice(0, 36);
    return `${el.tagName.toLowerCase()}${cls}${label ? ` « ${label} »` : ""}`;
  };
  const cache = new Map();
  const visible = (el) => {
    if (cache.has(el)) return cache.get(el);
    const r = el.getBoundingClientRect(), cs = getComputedStyle(el);
    const v = r.width > 0 && r.height > 0 && cs.visibility !== "hidden" && !el.closest("[hidden],[inert]") && el.checkVisibility({ opacityProperty: true, visibilityProperty: true, contentVisibilityAuto: true });
    cache.set(el, v);
    return v;
  };
  // La couche d'un élément : la fenêtre, le menu ou la barre flottante qui le porte.
  const OVER = "[role=dialog],[role=menu],[role=listbox],[role=tooltip],dialog,.dlg,.info-pop,.pal,.toast,.toasts";
  const layer = (el) => {
    for (let p = el; p && p !== document.body; p = p.parentElement) {
      const pos = getComputedStyle(p).position;
      if (p.matches(OVER) || pos === "fixed" || pos === "sticky") return p;
    }
    return document.body;
  };
  // La partie visible d'un rectangle, une fois rogné par les parents qui défilent ou qui coupent.
  const shown = (el, r) => {
    let { left, top, right, bottom } = r;
    for (let p = el; p && p !== document.documentElement; p = p.parentElement) {
      const cs = getComputedStyle(p);
      if (cs.overflowX !== "visible" || cs.overflowY !== "visible") {
        const q = p.getBoundingClientRect();
        if (cs.overflowX !== "visible") { left = Math.max(left, q.left); right = Math.min(right, q.right); }
        if (cs.overflowY !== "visible") { top = Math.max(top, q.top); bottom = Math.min(bottom, q.bottom); }
      }
      if (cs.position === "fixed") break;
    }
    left = Math.max(left, 0); top = Math.max(top, 0); right = Math.min(right, vw); bottom = Math.min(bottom, vh);
    return right - left > 1 && bottom - top > 1 ? { left, top, right, bottom, width: right - left, height: bottom - top } : null;
  };
  const SKIP = "svg,svg *,canvas,iframe,.xterm,.xterm *,.sr-only,option,script,style,noscript,.mermaid *,.fx,.fx *";

  // --- textes
  const texts = [];
  const w = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let n = w.nextNode(); n; n = w.nextNode()) {
    const el = n.parentElement;
    if (!n.textContent.trim() || !el || el.closest(SKIP) || !visible(el)) continue;
    const rg = document.createRange();
    rg.selectNodeContents(n);
    for (const q of rg.getClientRects()) {
      if (q.width < 3 || q.height < 5) continue;
      const s = shown(el, q);
      if (s) texts.push({ el, r: s, full: q, layer: layer(el) });
    }
  }
  const related = (a, b) => a === b || a.contains(b) || b.contains(a);
  const seen = new Set();
  for (const t of texts) {
    if (t.r.height < t.full.height * 0.6 || t.r.width < 3) continue;
    const top = document.elementFromPoint(t.r.left + t.r.width / 2, t.r.top + t.r.height / 2);
    if (!top || related(top, t.el) || top.closest("svg")?.parentElement === t.el) continue;
    if (layer(top) !== t.layer) continue;
    if (getComputedStyle(t.el).pointerEvents === "none") continue;
    // Un lien étendu à toute sa carte (`::after`) ne cache rien.
    const cs = getComputedStyle(top);
    const paints = !/^(transparent|rgba\(\d+, \d+, \d+, 0\))$/.test(cs.backgroundColor) || cs.backgroundImage !== "none";
    if (!paints) continue;
    const key = `${sel(t.el)}|${sel(top)}`;
    if (!seen.has(key)) { seen.add(key); out.covered.push(`${sel(t.el)} sous ${sel(top)}`); }
  }

  // --- commandes posées l'une sur l'autre (deux boutons à icône n'ont pas de texte à comparer)
  const controls = [...document.querySelectorAll("button,a[href],input,select,textarea,summary,[role=button]")]
    .filter((el) => visible(el) && !el.closest(".sr-only") && getComputedStyle(el).pointerEvents !== "none")
    .map((el) => ({ el, r: shown(el, el.getBoundingClientRect()), layer: layer(el) })).filter((c) => c.r && c.r.width > 6 && c.r.height > 6);
  controls.sort((a, b) => a.r.top - b.r.top);
  for (let i = 0; i < controls.length; i++) {
    for (let j = i + 1; j < controls.length && controls[j].r.top < controls[i].r.bottom; j++) {
      const a = controls[i], b = controls[j];
      if (related(a.el, b.el) || a.layer !== b.layer) continue;
      const x = Math.min(a.r.right, b.r.right) - Math.max(a.r.left, b.r.left), y = Math.min(a.r.bottom, b.r.bottom) - Math.max(a.r.top, b.r.top);
      // Un bouton entièrement dans un champ ou une ligne cliquable est voulu ; une prise partielle ne l'est pas.
      const inside = (p, q) => q.left >= p.left - 1 && q.right <= p.right + 1 && q.top >= p.top - 1 && q.bottom <= p.bottom + 1;
      const wide = (p, q) => p.width * p.height > q.width * q.height * 2.5;
      if ((inside(a.r, b.r) && wide(a.r, b.r)) || (inside(b.r, a.r) && wide(b.r, a.r))) continue;
      if (x > 3 && y > 3) out.overlap.push(`${sel(a.el)} × ${sel(b.el)} (${Math.round(x)}×${Math.round(y)} px)`);
    }
  }
  texts.sort((a, b) => a.r.top - b.r.top);
  for (let i = 0; i < texts.length; i++) {
    for (let j = i + 1; j < texts.length && texts[j].r.top < texts[i].r.bottom; j++) {
      const a = texts[i], b = texts[j];
      if (a.el === b.el || a.layer !== b.layer) continue;
      const x = Math.min(a.r.right, b.r.right) - Math.max(a.r.left, b.r.left), y = Math.min(a.r.bottom, b.r.bottom) - Math.max(a.r.top, b.r.top);
      // Une boîte de ligne dépasse un peu ses lettres : on tolère un tiers de la plus petite.
      if (x > 3 && y > Math.min(a.r.height, b.r.height) * 0.35) out.overlap.push(`${sel(a.el)} × ${sel(b.el)} (${Math.round(x)}×${Math.round(y)} px)`);
    }
  }

  // --- textes coupés
  for (const el of document.querySelectorAll("body *")) {
    if (el.closest(SKIP) || !visible(el) || el.matches("input,textarea,select")) continue;
    const cs = getComputedStyle(el);
    const own = [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim());
    const hidesX = cs.overflowX === "hidden" || cs.overflowX === "clip", hidesY = cs.overflowY === "hidden" || cs.overflowY === "clip";
    if (own && hidesX && el.clientWidth > 2 && el.scrollWidth > el.clientWidth + 1 && cs.textOverflow !== "ellipsis" && cs.webkitLineClamp === "none") out.cut.push(`${sel(el)} : ${el.scrollWidth} px dans ${el.clientWidth}`);
    if (hidesY && cs.webkitLineClamp === "none" && el.scrollHeight > el.clientHeight + 3 && el.clientHeight > 8 && !el.matches("main,body,.app,[class*=clamp],[class*=fade]") && !cs.maskImage?.includes("gradient")) {
      const r = el.getBoundingClientRect();
      const lost = texts.find((t) => el.contains(t.el) && (t.full.bottom > r.bottom + 3 && t.full.top < r.bottom - 2));
      if (lost) out.cut.push(`${sel(el)} : ligne coupée en bas (${sel(lost.el)})`);
    }
  }

  // --- alignements
  const CTRL = "button,.btn,input:not([type=checkbox]):not([type=radio]):not([type=range]),select,.seg,a.btn";
  const mis = new Set();
  const add = (s) => { if (!mis.has(s)) { mis.add(s); out.misaligned.push(s); } };
  for (const el of document.querySelectorAll("body *")) {
    if (el.closest(SKIP) || !visible(el)) continue;
    const cs = getComputedStyle(el);
    const kids = [...el.children].filter((k) => visible(k) && !["absolute", "fixed"].includes(getComputedStyle(k).position));
    if (cs.display.endsWith("flex") && cs.flexDirection.startsWith("row") && kids.length > 1) {
      // Les enfants d'une même ligne (le reste est passé à la ligne).
      const lines = [];
      for (const k of kids) {
        const r = k.getBoundingClientRect();
        const l = lines.find((L) => r.top < L.bottom - 2 && r.bottom > L.top + 2);
        if (l) { l.kids.push([k, r]); l.top = Math.min(l.top, r.top); l.bottom = Math.max(l.bottom, r.bottom); } else lines.push({ top: r.top, bottom: r.bottom, kids: [[k, r]] });
      }
      for (const L of lines) {
        // Une ligne de liste cliquable n'a pas à faire la hauteur de ses boutons.
        // Un interrupteur et une icône sans cadre ont leur propre taille : seul leur centre compte.
        const c = L.kids.filter(([k]) => k.matches(CTRL) && !k.matches(".row-main"));
        const free = (k) => k.matches("[role=switch]") || k.matches(".icon-btn,.link-btn") || (k.matches("button") && k.children.length === 1 && k.firstElementChild.matches("svg") && !k.textContent.trim());
        for (let i = 1; i < c.length; i++) {
          const [a, ra] = c[i - 1], [b, rb] = c[i];
          const dh = Math.abs(ra.height - rb.height), dc = Math.abs(ra.top + ra.height / 2 - rb.top - rb.height / 2);
          if (dh > 0.9 && dh < 14 && !free(a) && !free(b)) add(`hauteurs ${Math.round(ra.height * 10) / 10}/${Math.round(rb.height * 10) / 10} : ${sel(a)} et ${sel(b)}`);
          else if (dc > 1.2 && dc < 14) add(`centrés à ${Math.round(dc * 10) / 10} px : ${sel(a)} et ${sel(b)}`);
        }
        if (cs.alignItems === "center" && el.matches("button,a,.btn,summary,label")) {
          const icon = L.kids.find(([k]) => k.matches("svg"));
          // Deux lignes de texte : l'icône est centrée sur l'ensemble.
          const own = icon ? texts.filter((x) => el.contains(x.el) && !x.el.closest("svg")) : [];
          const whole = shown(el, el.getBoundingClientRect())?.height > el.getBoundingClientRect().height - 1;
          const t = whole && own.length && { full: { top: Math.min(...own.map((x) => x.full.top)), bottom: Math.max(...own.map((x) => x.full.bottom)) } };
          if (t) t.full.height = t.full.bottom - t.full.top;
          if (t && t.full.top < icon[1].bottom && t.full.bottom > icon[1].top && el.getBoundingClientRect().height < 60) {
            const d = Math.abs(icon[1].top + icon[1].height / 2 - t.full.top - t.full.height / 2);
            if (d > 2) add(`icône à ${Math.round(d * 10) / 10} px de son texte : ${sel(el)}`);
          }
        }
      }
    }
    // Des frères empilés presque alignés à gauche : 1 à 3 px d'écart ne se veut jamais.
    if (kids.length > 1 && !el.closest("pre,code,.md,table") && (cs.display === "block" || cs.display === "grid" || (cs.display.endsWith("flex") && cs.flexDirection === "column"))) {
      for (let i = 1; i < kids.length; i++) {
        const a = kids[i - 1].getBoundingClientRect(), b = kids[i].getBoundingClientRect();
        if (b.top < a.bottom - 1 || getComputedStyle(kids[i]).display.startsWith("inline") || getComputedStyle(kids[i - 1]).display.startsWith("inline")) continue;
        const d = Math.abs(a.left - b.left);
        // Centrés l'un sous l'autre : leurs bords diffèrent parce que leurs largeurs diffèrent.
        if (Math.abs(a.left + a.width / 2 - b.left - b.width / 2) < 1) continue;
        if (d > 0.9 && d < 4) add(`bord gauche décalé de ${Math.round(d * 10) / 10} px : ${sel(kids[i - 1])} et ${sel(kids[i])}`);
      }
    }
  }

  // --- ce qui sort de son cadre
  const framed = (cs) => ["Left", "Right", "Top", "Bottom"].every((k) => parseFloat(cs[`border${k}Width`]) > 0 && cs[`border${k}Style`] !== "none" && !/^(transparent|rgba\(\d+, \d+, \d+, 0\))$/.test(cs[`border${k}Color`]));
  const boxes = [...document.querySelectorAll("button,input,select,textarea,.seg,.pill,.badge,li,section,fieldset,article,table,pre")].filter((el) => !el.closest(SKIP) && visible(el)).map((el) => ({ el, r: el.getBoundingClientRect() }));
  for (const { el, r } of [...boxes, ...texts.map((t) => ({ el: t.el, r: t.full }))]) {
    const own = getComputedStyle(el);
    if (own.position === "absolute" || (own.overflowX !== "visible" && r.width > el.clientWidth)) continue;
    for (let p = el.parentElement; p && p !== document.body; p = p.parentElement) {
      const cs = getComputedStyle(p);
      if (cs.overflowX !== "visible" || cs.overflowY !== "visible" || cs.position === "absolute" || cs.position === "fixed") break;
      if (!framed(cs)) continue;
      const q = p.getBoundingClientRect(), dx = Math.max(r.right - q.right, q.left - r.left), dy = Math.max(r.bottom - q.bottom, q.top - r.top);
      if (dx > 1 || dy > 3) out.outside.push(`${sel(el)} sort de ${sel(p)} (${Math.round(Math.max(dx, dy))} px)`);
      break;
    }
  }

  // --- ce qui flotte
  for (const el of document.querySelectorAll(OVER)) {
    if (!visible(el) || el.closest("[aria-hidden=true]")) continue;
    const r = el.getBoundingClientRect();
    if (r.left < -1 || r.right > vw + 1 || r.top < -1 || r.bottom > vh + 1) out.floating.push(`${sel(el)} (x ${Math.round(r.left)}→${Math.round(r.right)} / ${vw}, y ${Math.round(r.top)}→${Math.round(r.bottom)} / ${vh})`);
  }
  for (const k of Object.keys(out)) out[k] = [...new Set(out[k])];
  return out;
}
