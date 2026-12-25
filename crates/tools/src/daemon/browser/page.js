// Runs in an isolated world of the page: the page's own scripts neither see nor change any of this.
// `op` is one of the operations below; the text of the page is only ever returned as data.
(function (op, arg) {
  const S = globalThis.__neo || (globalThis.__neo = { next: 1, ids: new WeakMap(), els: new Map() });
  const LABEL_MAX = 80;
  const one = (s) => String(s || "").replace(/\s+/g, " ").trim();
  // The page must not be able to write what looks like one of our element numbers.
  const plain = (s) => s.replace(/\[(\d+)\]/g, "($1)");
  const cut = (s, n) => (s.length > n ? s.slice(0, n - 1) + "…" : s);

  const SKIP = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "HEAD", "META", "LINK", "OBJECT", "EMBED"]);
  const BLOCK = /^(block|flex|grid|list-item|table|table-row|flow-root)$/;
  const ROLES = new Set(["button", "link", "checkbox", "radio", "tab", "menuitem", "menuitemcheckbox", "menuitemradio",
    "switch", "option", "combobox", "textbox", "searchbox", "slider", "spinbutton", "treeitem"]);

  function visible(el) {
    try {
      if (el.checkVisibility) return el.checkVisibility({ opacityProperty: true, visibilityProperty: true });
    } catch (e) { /* older engine */ }
    const c = el.ownerDocument.defaultView.getComputedStyle(el);
    return c.display !== "none" && c.visibility !== "hidden" && c.opacity !== "0";
  }

  function kind(el) {
    const role = one(el.getAttribute("role")).toLowerCase();
    if (ROLES.has(role)) return role;
    switch (el.tagName) {
      case "A": return el.hasAttribute("href") ? "link" : "";
      case "BUTTON": case "SUMMARY": return "button";
      case "SELECT": return "select";
      case "TEXTAREA": return "textbox";
      case "INPUT": {
        const t = (el.type || "text").toLowerCase();
        if (t === "hidden") return "";
        if (["submit", "button", "reset", "image"].includes(t)) return "button";
        if (["checkbox", "radio", "file", "range", "color"].includes(t)) return t;
        return t === "password" ? "password field" : "textbox";
      }
    }
    if (el.isContentEditable && !(el.parentElement && el.parentElement.isContentEditable)) return "textbox";
    if (el.hasAttribute("onclick")) return "clickable";
    if (el.children.length < 8 && el.parentElement) {
      const w = el.ownerDocument.defaultView;
      if (w.getComputedStyle(el).cursor === "pointer" && w.getComputedStyle(el.parentElement).cursor !== "pointer" &&
          !el.closest("a[href],button,label,select,[role=button],[role=link]") &&
          !el.querySelector("a[href],button,input,select,textarea,[role=button],[role=link]")) return "clickable";
    }
    return "";
  }

  function label(el) {
    const doc = el.ownerDocument;
    let t = one(el.getAttribute("aria-label"));
    if (!t && el.getAttribute("aria-labelledby")) {
      t = one(el.getAttribute("aria-labelledby").split(/\s+/).map((i) => doc.getElementById(i)).filter(Boolean)
        .map((e) => e.innerText || e.textContent).join(" "));
    }
    if (!t && el.labels && el.labels.length) {
      // The words around the field, not the choices or the text it holds itself.
      t = one([...el.labels].map((l) => {
        const c = l.cloneNode(true);
        c.querySelectorAll("select,textarea,button,script,style").forEach((x) => x.remove());
        return c.textContent;
      }).join(" "));
    }
    if (!t && el.tagName === "INPUT" && ["submit", "button", "reset"].includes(el.type)) t = one(el.value) || el.type;
    if (!t && !["INPUT", "SELECT", "TEXTAREA"].includes(el.tagName)) t = one(el.innerText);
    if (!t) t = one(el.getAttribute("placeholder")) || one(el.getAttribute("alt")) || one(el.getAttribute("title"));
    if (!t) {
      const img = el.querySelector && el.querySelector("img[alt],svg title");
      if (img) t = one(img.getAttribute("alt") || img.textContent);
    }
    if (!t) t = one(el.getAttribute("name")) || one(el.id);
    return cut(plain(t).replace(/"/g, "'"), LABEL_MAX);
  }

  function idOf(el) {
    let id = S.ids.get(el);
    if (!id) {
      id = S.next++;
      S.ids.set(el, id);
      S.els.set(id, new WeakRef(el));
    }
    return id;
  }

  function get(id) {
    const r = S.els.get(id);
    const el = r && r.deref();
    return el && el.isConnected ? el : null;
  }

  const refs = [];
  function describe(el, k) {
    const id = idOf(el), who = k + ' "' + label(el) + '"';
    refs.push([id, who]);
    let s = "[" + id + "] " + who;
    if (k === "link") {
      try {
        const u = new URL(el.href);
        if (/^https?:$/.test(u.protocol)) {
          s += " → " + cut(u.origin === location.origin ? u.pathname + u.search : u.host + u.pathname, 80);
        }
      } catch (e) { /* no usable address */ }
    }
    if (k === "textbox" && el.value) s += ' = "' + cut(plain(one(el.value)), 200) + '"';
    if (k === "password field" && el.value) s += " (filled)";
    if (k === "checkbox" || k === "radio" || k === "switch") {
      s += el.checked || el.getAttribute("aria-checked") === "true" ? " (checked)" : " (not checked)";
    }
    if (k === "select") {
      const all = [...el.options].map((o) => one(o.label || o.text));
      const now = [...el.selectedOptions].map((o) => one(o.label || o.text)).join(", ");
      s += ' = "' + cut(plain(now), 80) + '" of: ' + all.slice(0, 30).map((o) => cut(plain(o), 40)).join(" | ") +
        (all.length > 30 ? " | … (" + all.length + ")" : "");
    }
    if (el.getAttribute("aria-expanded")) s += el.getAttribute("aria-expanded") === "true" ? " (open)" : " (closed)";
    if (el.disabled || el.getAttribute("aria-disabled") === "true") s += " (disabled)";
    if (el.required && !el.value) s += " (required)";
    return s;
  }

  function snapshot() {
    const out = [];
    let count = 0;
    const nl = () => { if (out.length && out[out.length - 1] !== "\n") out.push("\n"); };
    function walk(node, depth) {
      if (++count > 60000 || depth > 200) return;
      if (node.nodeType === 3) {
        const t = plain(node.data.replace(/\s+/g, " "));
        if (t !== " " || (out.length && !/\s$/.test(out[out.length - 1]))) out.push(t);
        return;
      }
      if (node.nodeType !== 1 && node.nodeType !== 11 && node.nodeType !== 9) return;
      if (node.nodeType === 1) {
        const el = node;
        if (SKIP.has(el.tagName)) return;
        const css = el.ownerDocument.defaultView.getComputedStyle(el);
        if (css.display === "none") return;
        if (css.display !== "contents" && !visible(el)) return;
        const block = BLOCK.test(css.display);
        if (block) nl();
        if (el.tagName === "IFRAME" || el.tagName === "FRAME") {
          let doc = null;
          try { doc = el.contentDocument; } catch (e) { /* another site */ }
          nl();
          if (doc && doc.body) walk(doc.body, depth + 1);
          else {
            let host = "";
            try { host = new URL(el.src).host; } catch (e) { /* none */ }
            out.push("(frame" + (host ? " from " + host : "") + ": content not readable)");
          }
          nl();
          return;
        }
        if (el.tagName === "BR") { nl(); return; }
        if (el.tagName === "HR") { nl(); out.push("---"); nl(); return; }
        if (el.tagName === "IMG") {
          const alt = one(el.getAttribute("alt"));
          if (alt) out.push(" (image: " + cut(plain(alt), 120) + ") ");
          return;
        }
        if (el.tagName === "svg") return;
        const h = /^H([1-6])$/.exec(el.tagName);
        if (h) { nl(); out.push("#".repeat(+h[1]) + " "); }
        if (el.tagName === "LI") { nl(); out.push("- "); }
        if (el.tagName === "TD" || el.tagName === "TH") out.push(" | ");
        const k = kind(el);
        if (k) {
          const inner = el.querySelector("a[href],button,input,select,textarea,[role=button]");
          out.push(" " + describe(el, k) + " ");
          if (!inner || k === "select") { if (block) nl(); return; }
        }
        const kids = el.shadowRoot ? [el.shadowRoot] : [];
        if (el.tagName === "SLOT" && el.assignedNodes().length) {
          for (const c of el.assignedNodes()) walk(c, depth + 1);
        } else if (kids.length) {
          for (const c of kids) walk(c, depth + 1);
        } else {
          for (const c of el.childNodes) walk(c, depth + 1);
        }
        if (block || h) nl();
        return;
      }
      for (const c of node.childNodes) walk(c, depth + 1);
    }
    if (document.body) walk(document.body, 0);
    const text = out.join("").replace(/[ \t]+/g, " ").replace(/ ?\n ?/g, "\n").replace(/\n{3,}/g, "\n\n").trim();
    const e = document.scrollingElement || document.documentElement;
    return {
      url: location.href, title: cut(one(document.title), 200), text, refs: refs.slice(0, 1500),
      y: Math.round(e ? e.scrollTop : 0), height: Math.round(e ? e.scrollHeight : 0), view: innerHeight,
    };
  }

  // The offset of the frames around an element: its rectangle is relative to its own frame.
  function offset(el) {
    let x = 0, y = 0, w = el.ownerDocument.defaultView;
    while (w && w !== w.parent && w.frameElement) {
      const r = w.frameElement.getBoundingClientRect();
      x += r.left + w.frameElement.clientLeft;
      y += r.top + w.frameElement.clientTop;
      w = w.parent;
    }
    return { x, y };
  }

  function point(el) {
    el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    const r = [...el.getClientRects()].find((b) => b.width > 0 && b.height > 0);
    if (!r) return { error: "this element is not displayed any more" };
    const w = el.ownerDocument.defaultView;
    const x = (Math.max(r.left, 0) + Math.min(r.right, w.innerWidth)) / 2;
    const y = (Math.max(r.top, 0) + Math.min(r.bottom, w.innerHeight)) / 2;
    let h = el.ownerDocument.elementFromPoint(x, y);
    while (h && h.shadowRoot) {
      const deeper = h.shadowRoot.elementFromPoint(x, y);
      if (!deeper || deeper === h) break;
      h = deeper;
    }
    const mine = h && (h === el || el.contains(h) || h.contains(el) || (el.labels && [...el.labels].some((l) => l.contains(h))) ||
      (h.getRootNode().host && el.contains(h.getRootNode().host)));
    if (!mine) {
      return { error: "this element is covered by another one" + (h ? ' ("' + cut(one(h.innerText) || h.tagName.toLowerCase(), 80) + '")' : "") +
        ": close what covers it first" };
    }
    const o = offset(el);
    return { x: x + o.x, y: y + o.y };
  }

  if (op === "snapshot") return snapshot();
  if (op === "where") return { host: location.host, ready: document.readyState === "complete" };
  if (op === "scroll") {
    const e = document.scrollingElement || document.documentElement;
    if (arg.to === "top") e.scrollTop = 0;
    else if (arg.to === "bottom") e.scrollTop = e.scrollHeight;
    else e.scrollBy({ top: (arg.to === "up" ? -0.85 : 0.85) * innerHeight, behavior: "instant" });
    return {};
  }
  const el = get(arg.ref);
  if (!el) return { error: "gone" };
  const k = kind(el) || el.tagName.toLowerCase();
  const who = k + ' "' + label(el) + '"';
  // Exactly the element the person was shown.
  if (arg.element && arg.element !== who) return { error: "gone" };
  if (el.disabled) return { error: who + " is disabled" };
  if (op === "point") return Object.assign({ who }, point(el));
  if (op === "focus") {
    if (k !== "textbox" && k !== "password field" && k !== "searchbox" && k !== "combobox" && k !== "spinbutton") {
      return { error: who + " does not take text" };
    }
    if (el.readOnly) return { error: who + " is read-only" };
    el.scrollIntoView({ block: "center", behavior: "instant" });
    el.focus();
    // Dates, times and numbers have no text to insert into: their value is set.
    if (el.tagName === "INPUT" && /^(date|time|month|week|datetime-local|number|range|color)$/.test(el.type)) {
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
      set.call(el, arg.text);
      if (arg.text && el.value === "") return { error: who + " refuses this value (type " + el.type + ")" };
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
      return { who, done: true };
    }
    if (arg.append) {
      if (el.setSelectionRange && el.type !== "email") el.setSelectionRange(el.value.length, el.value.length);
    } else if (el.select) el.select();
    else el.ownerDocument.getSelection().selectAllChildren(el);
    return { who };
  }
  if (op === "choose") {
    if (el.tagName !== "SELECT") return { error: who + " is not a list of choices" };
    const want = one(arg.option).toLowerCase();
    const all = [...el.options];
    const o = all.find((o) => one(o.label || o.text).toLowerCase() === want) || all.find((o) => o.value.toLowerCase() === want);
    if (!o) return { error: "no such choice in " + who };
    if (o.disabled) return { error: "this choice is disabled" };
    if (el.multiple) o.selected = true;
    else el.value = o.value, el.selectedIndex = o.index;
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
    return { who };
  }
  return { error: "unknown operation" };
})
