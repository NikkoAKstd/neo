// Artefacts fictifs pour les captures. Le serveur jetable n'a pas le démon d'outils : l'agent ne peut pas appeler
// l'outil `artifact`. Les écrans des artefacts lisent donc ces données par `/api/artifacts` (réponses fixes, comme
// `fakeCost`), le reste de la page parle au vrai serveur.

import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const now = Date.now();
const min = 60_000;

const LANDING = `<!doctype html>
<html lang="fr"><head><meta charset="utf-8"><title>Atelier Lumen</title>
<style>
  *{box-sizing:border-box} body{margin:0;font:16px/1.55 system-ui,sans-serif;color:#1f2230;background:#fbfaf6}
  header{display:flex;justify-content:space-between;align-items:center;padding:20px 48px;border-bottom:1px solid #e7e4da}
  .logo{font-weight:800;letter-spacing:-.03em;font-size:20px} nav a{margin-left:24px;color:#4a4f63;text-decoration:none;font-weight:500}
  .hero{display:grid;grid-template-columns:1.2fr 1fr;gap:40px;align-items:center;padding:56px 48px}
  h1{font-size:46px;line-height:1.05;letter-spacing:-.04em;margin:0 0 16px} .hero p{color:#4a4f63;font-size:18px;max-width:34ch}
  .cta{display:inline-block;margin-top:18px;padding:12px 20px;border-radius:8px;background:#e8590c;color:#fff;font-weight:700;text-decoration:none;box-shadow:0 3px 0 #a33d06}
  .card{border:1px solid #e7e4da;border-radius:14px;background:#fff;padding:22px;box-shadow:0 10px 30px rgba(30,30,20,.06)}
  .stat{display:flex;justify-content:space-between;padding:10px 0;border-bottom:1px dashed #e7e4da} .stat b{font-size:22px}
  .grid{display:grid;grid-template-columns:repeat(3,1fr);gap:16px;padding:0 48px 48px}
  .grid div{border:1px solid #e7e4da;border-radius:12px;padding:18px;background:#fff} .grid h3{margin:0 0 6px}
</style></head>
<body>
<header><span class="logo">Atelier Lumen</span><nav><a href="#">Services</a><a href="#">Réalisations</a><a href="#">Contact</a></nav></header>
<section class="hero"><div><h1>Des sites qui chargent vite et se lisent bien.</h1>
<p>Studio indépendant : conception, développement et hébergement sobre pour les petites équipes.</p>
<a class="cta" href="#">Demander un devis</a></div>
<div class="card"><div class="stat"><span>Temps de chargement</span><b>0,8 s</b></div><div class="stat"><span>Score d'accessibilité</span><b>100</b></div><div class="stat"><span>Projets livrés</span><b>42</b></div></div></section>
<section class="grid"><div><h3>Conception</h3>Maquettes, contenus et parcours, validés avec vous.</div><div><h3>Développement</h3>Pages statiques, rapides, sans traceur.</div><div><h3>Suivi</h3>Mises à jour et mesures chaque mois.</div></section>
</body></html>`;

const GUIDE = `# Guide de déploiement sur le VPS

Ce guide installe **neo-server** sur un VPS Debian, derrière Tailscale.

## 1. Préparer l'hôte

1. Créer un utilisateur dédié : \`adduser --system neo\`.
2. Installer Tailscale et rejoindre le tailnet.
3. Ouvrir uniquement le port SSH ; le reste passe par \`tailscale serve\`.

## 2. Installer le service

| Étape | Commande | Durée |
|---|---|---|
| Binaire | \`install -m 755 neo-server /usr/local/bin/\` | 1 min |
| Service | \`systemctl enable --now neo\` | 1 min |
| Exposition | \`tailscale serve --bg 8642\` | 30 s |

## 3. Vérifier

\`\`\`bash
curl -s http://127.0.0.1:8642/health
systemctl status neo --no-pager
\`\`\`

> Une sauvegarde nocturne de la base est conseillée avant toute mise à jour.
`;

const LOGO = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 240 120"><rect x="8" y="8" width="224" height="104" rx="18" fill="#1f2230"/><path d="M60 60 L84 36 L108 60 L84 84 Z" fill="#f7a501"/><path d="M72 60 L84 48 L96 60 L84 72 Z" fill="#1f2230"/><text x="124" y="70" font-family="system-ui,sans-serif" font-size="26" font-weight="800" fill="#eeefe9">Lumen</text></svg>`;

const LOCK = `use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

/// Écrit le verrou de façon atomique : un fichier temporaire, puis un renommage.
pub fn write_lock(dir: &Path, pid: u32) -> std::io::Result<()> {
    let tmp = dir.join(".lock.tmp");
    let mut f = OpenOptions::new().write(true).create(true).truncate(true).open(&tmp)?;
    writeln!(f, "{pid}")?;
    f.sync_all()?;
    fs::rename(&tmp, dir.join("neo.lock"))
}
`;

const art = (id, title, kind, language, version, ageMin, content, session) => ({
  meta: { id, profile: "default", owner: null, session_id: session, title, kind, language, version, size: new TextEncoder().encode(content).length, created_at: now - (ageMin + 90) * min, updated_at: now - ageMin * min, folder_id: null, project_id: null },
  content,
});

export const ARTIFACTS = [
  art("art_5f1c2a9e0b7d4c31", "Page d'accueil — Atelier Lumen", "html", "", 3, 4, LANDING, null),
  art("art_9a03be4471c2d8e5", "Guide de déploiement sur le VPS", "markdown", "", 2, 38, GUIDE, null),
  art("art_7b3a91d5c0e24f18", "Vidéo : le logo Lumen s'anime", "video", "", 1, 12, "/workspace/demo-session/videos/logo-anime.webm", null),
  art("art_c47d10f2e8a95b66", "Logo Lumen", "svg", "", 1, 75, LOGO, null),
  art("art_e2b8f6a13d904c07", "Verrou atomique (lock.rs)", "code", "rust", 4, 160, LOCK, null),
  art("art_0d7e3c5b91f24a88", "Notes de réunion — feuille de route CLI", "markdown", "", 1, 1440, "# Feuille de route CLI\n\n- Complétion des commandes\n- Thème clair\n- Export JSON des sessions\n", null),
];

/** Un tableau de bord vivant : la page dessine ce que le serveur lui envoie (`window.neo.data`). */
const SALES = `<!doctype html>
<html lang="fr"><head><meta charset="utf-8"><title>Commandes de la boutique</title>
<style>
  *{box-sizing:border-box} body{margin:0;padding:32px 36px;font:15px/1.5 system-ui,sans-serif;color:#1f2230;background:#fbfaf6}
  h1{font-size:26px;letter-spacing:-.03em;margin:0 0 20px} .row{display:grid;grid-template-columns:repeat(3,1fr);gap:28px;border-block:1px solid #e7e4da;padding:18px 0;margin-bottom:26px}
  .n{font-size:34px;font-weight:750;letter-spacing:-.04em;font-variant-numeric:tabular-nums} .l{color:#5a5f73}
  .bars{display:flex;align-items:flex-end;gap:12px;height:190px} .bars div{flex:1;background:#d97b29;border-radius:4px 4px 0 0} .days{display:flex;gap:12px;color:#5a5f73;margin-top:6px} .days span{flex:1;text-align:center}
</style></head><body>
<h1>Commandes de la boutique</h1>
<div class="row"><div><div class="n" id="today">…</div><div class="l">aujourd'hui</div></div><div><div class="n" id="week">…</div><div class="l">sur sept jours</div></div><div><div class="n" id="stock">…</div><div class="l">articles à réassortir</div></div></div>
<div class="bars" id="bars"></div><div class="days" id="days"></div>
<script>
  const el = (id) => document.getElementById(id);
  const render = (d) => {
    if (d.orders) {
      const days = d.orders.days, max = Math.max(...days.map((x) => x.n));
      el("today").textContent = days.at(-1).n;
      el("week").textContent = days.reduce((s, x) => s + x.n, 0);
      el("bars").innerHTML = days.map((x) => '<div style="height:' + Math.round((100 * x.n) / max) + '%"></div>').join("");
      el("days").innerHTML = days.map((x) => "<span>" + x.day + "</span>").join("");
    }
    if (d.stock) el("stock").textContent = d.stock.low;
  };
  addEventListener("neo:data", () => render(window.neo.data));
  render(window.neo.data);
</script></body></html>`;
export const LIVE_ID = "art_3e8d70b1a6f2c945";
const LIVE_PAGE = art(LIVE_ID, "Commandes de la boutique", "html", "", 2, 55, SALES, null);
const liveOf = () => ({
  every_s: 900,
  fresh_at: Math.floor(Date.now() / 1000) - 240,
  tried_at: Math.floor(Date.now() / 1000) - 240,
  data: { orders: { days: [["lun.", 31], ["mar.", 28], ["mer.", 42], ["jeu.", 37], ["ven.", 55], ["sam.", 61], ["dim.", 24]].map(([day, n]) => ({ day, n })) }, stock: { low: 6 } },
  errors: {},
  sources: [{ name: "orders", line: "orders: HTTP tool commandes_boutique" }, { name: "stock", line: "stock: script stock.py" }],
});

const versionsOf = (a) =>
  Array.from({ length: a.meta.version }, (_, i) => {
    const v = a.meta.version - i;
    return { version: v, note: v === 1 ? "" : v === a.meta.version ? "mise en page" : "contenu", author: v === 2 && a.meta.version > 2 ? "user" : "agent", size: a.meta.size, created_at: a.meta.updated_at - i * 7 * min };
  });

/** Répond aux routes `/api/artifacts*` avec les artefacts ci-dessus. */
/** Une courte vidéo de démonstration (motif de test d'ffmpeg, VP8) : le fichier que l'artefact vidéo « pointe ». */
let demoVideo = null;
const videoBytes = () => {
  if (!demoVideo) {
    const out = join(mkdtempSync(join(tmpdir(), "neo-shot-")), "logo-anime.webm");
    execFileSync("ffmpeg", ["-v", "error", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=24:duration=3", "-c:v", "libvpx", "-b:v", "300k", out]);
    demoVideo = readFileSync(out);
  }
  return demoVideo;
};

/** Dossiers de démonstration : (id, nom) et le dossier de chaque artefact. */
const FOLDERS = [["afd_00000000000000a1", "Atelier Lumen"], ["afd_00000000000000a2", "Notes internes"]];
const IN_FOLDER = { art_5f1c2a9e0b7d4c31: 0, art_c47d10f2e8a95b66: 0, art_7b3a91d5c0e24f18: 0, art_9a03be4471c2d8e5: 1, art_0d7e3c5b91f24a88: 1 };

/** Un faux serveur d'artefacts AVEC ÉTAT (dossiers, déplacement, suppression, actions groupées) : chaque contexte de navigateur a le sien. */
export const fakeArtifacts = ({ live = false } = {}) => async ({ context }) => {
  const items = [...(live ? [LIVE_PAGE] : []), ...ARTIFACTS].map((a) => ({ ...a, meta: { ...a.meta, folder_id: IN_FOLDER[a.meta.id] === undefined ? null : FOLDERS[IN_FOLDER[a.meta.id]][0] } }));
  const folders = FOLDERS.map(([id, name]) => ({ id, profile: "default", owner: null, name, created_at: now - 1e7 }));
  const withCount = () => folders.map((f) => ({ ...f, count: items.filter((a) => a.meta.folder_id === f.id).length }));
  const body = (route) => { try { return route.request().postDataJSON() ?? {}; } catch { return {}; } };
  const place = (a, b) => {
    if ("folder_id" in b) a.meta.folder_id = b.folder_id;
    if ("project_id" in b) a.meta.project_id = b.project_id;
  };
  // Le fichier de l'espace de travail que lit un artefact vidéo.
  await context.route(/\/api\/fs\/download\?/, (route) => route.fulfill({ status: 200, contentType: "video/webm", body: videoBytes() }));
  await context.route(/\/api\/artifact-folders(\/|\?|$)/, (route) => {
    const m = route.request().method();
    const id = new URL(route.request().url()).pathname.split("/")[3];
    if (m === "GET") return route.fulfill({ json: { folders: withCount() } });
    if (m === "POST") {
      const f = { id: `afd_${String(folders.length + 1).padStart(16, "0")}`, profile: "default", owner: null, name: body(route).name, created_at: Date.now() };
      folders.push(f);
      return route.fulfill({ json: { ok: true, folder: { ...f, count: 0 } } });
    }
    const f = folders.find((x) => x.id === id);
    if (!f) return route.fulfill({ status: 404, json: { detail: "Folder not found" } });
    if (m === "PATCH") f.name = body(route).name;
    if (m === "DELETE") { folders.splice(folders.indexOf(f), 1); items.forEach((a) => a.meta.folder_id === id && (a.meta.folder_id = null)); }
    return route.fulfill({ json: { ok: true, folder: { ...f, count: 0 } } });
  });
  await context.route(/\/api\/artifacts\/bulk$/, (route) => {
    const b = body(route);
    let n = 0;
    for (const id of b.ids ?? []) {
      const i = items.findIndex((a) => a.meta.id === id);
      if (i < 0) continue;
      n++;
      if (b.action === "delete") items.splice(i, 1);
      else place(items[i], b);
    }
    return route.fulfill({ json: { ok: true, done: n, skipped: (b.ids ?? []).length - n } });
  });
  await context.route(/\/api\/artifacts(\/|\?|$)/, (route) => {
    const url = new URL(route.request().url());
    const parts = url.pathname.split("/").filter(Boolean); // api, artifacts, id?, versions?
    if (parts.length === 2) {
      const kind = url.searchParams.get("kind");
      const q = (url.searchParams.get("q") ?? "").toLowerCase();
      const folder = url.searchParams.get("folder");
      const project = url.searchParams.get("project");
      const sel = (v, have) => !v || (v === "none" ? have === null : have === v);
      const list = items.map((a) => a.meta).filter((a) => (!kind || a.kind === kind) && (!q || a.title.toLowerCase().includes(q)) && sel(folder, a.folder_id) && sel(project, a.project_id));
      return route.fulfill({ json: { artifacts: list } });
    }
    const a = items.find((x) => x.meta.id === parts[2]);
    if (!a) return route.fulfill({ status: 404, json: { detail: "Artifact not found" } });
    if (route.request().method() === "DELETE") { items.splice(items.indexOf(a), 1); return route.fulfill({ json: { ok: true } }); }
    if (route.request().method() === "PATCH") {
      const b = body(route);
      if (b.title) a.meta.title = b.title;
      place(a, b);
      return route.fulfill({ json: { ok: true, artifact: a.meta } });
    }
    if (parts[3] === "live") return route.fulfill({ json: { live: a.meta.id === LIVE_ID ? liveOf() : null, can_edit: true } });
    if (parts[3] === "versions") return route.fulfill({ json: { versions: versionsOf(a) } });
    const v = Number(url.searchParams.get("version")) || a.meta.version;
    return route.fulfill({ json: { artifact: a.meta, version: { version: v, content: a.content, note: "", author: "agent", created_at: a.meta.updated_at } } });
  });
};
