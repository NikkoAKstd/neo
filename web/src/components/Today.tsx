"use client";

import { askConfirm } from "./Dialogs";
import { tr, trn } from "@/lib/i18n";
import Link from "next/link";
import { useEffect, useRef, useState } from "react";
import { Icon } from "./Icon";
import { WIDGETS } from "./today/Widgets";
import { longDate } from "@/lib/today";
import { configDoc, FEED_SEEN_EVENT, listFeed, markFeedSeen, putConfig } from "@/lib/settings";
import { layoutPatch, layoutTextFromDoc, type SyncState } from "@/lib/layoutsync";
import { useConvState } from "@/lib/useConversation";
import {
  LAYOUT_KEY,
  SPECS,
  addWidget,
  addable,
  freshDefault,
  moveBefore,
  moveWidget,
  parseLayout,
  removeWidget,
  aloneOnRow,
  resizeWidget,
  serialize,
  setConfig,
  specOf,
  type Layout,
  type Widget,
  type WidgetType,
} from "@/lib/widgets";

/** Le cadre d'un widget : titre, filtres rapides, réglages ; en personnalisation, poignée, flèches, largeur, retrait. */
function Frame({ w, alone, editing, now, first, last, drag, onChange, onMove, onSize, onRemove }: {
  w: Widget;
  alone: boolean;
  editing: boolean;
  now: Date;
  first: boolean;
  last: boolean;
  drag: { over: boolean; start: () => void; end: () => void; enter: () => void; drop: () => void };
  onChange: (p: Record<string, string | boolean | string[]>) => void;
  onMove: (d: -1 | 1) => void;
  onSize: (s: 1 | 2) => void;
  onRemove: () => void;
}) {
  const [open, setOpen] = useState(false);
  const spec = specOf(w.type);
  const def = WIDGETS[w.type];
  const { Body, Settings, Quick } = def;
  return (
    <section
      className={`panel today-panel tw${w.size === 2 ? " wide" : ""}${alone ? " tw-fill" : ""}${editing ? " editing" : ""}${drag.over ? " over" : ""}`}
      aria-label={spec.label}
      data-tour={w.type}
      onDragOver={(e) => editing && (e.preventDefault(), drag.enter())}
      onDrop={(e) => {
        if (!editing) return;
        e.preventDefault();
        drag.drop();
      }}
    >
      <div className="today-head">
        <h2>
          {editing && (
            <span className="tw-grip" draggable onDragStart={(e) => (e.dataTransfer.setData("text/plain", w.id), e.dataTransfer.effectAllowed = "move", drag.start())} onDragEnd={drag.end} title={tr("Glisser pour déplacer")}>
              <Icon name="grip" size={15} />
            </span>
          )}
          <Icon name={def.icon} size={15} /> {spec.label}
        </h2>
        <div className="tw-tools">
          {!editing && Quick && <Quick cfg={w.config} set={onChange} />}
          {Settings && (
            <button type="button" className={`icon-btn tw-set${open ? " on" : ""}`} aria-label={tr("Réglages de {0}", spec.label)} aria-expanded={open} title={tr("Filtres et réglages")} onClick={() => setOpen((o) => !o)}>
              <Icon name="sliders" size={15} />
            </button>
          )}
          {editing ? (
            <>
              <button type="button" className="icon-btn" aria-label={tr("Monter {0}", spec.label)} title={tr("Monter")} disabled={first} onClick={() => onMove(-1)}>
                <Icon name="chevronUp" size={15} />
              </button>
              <button type="button" className="icon-btn" aria-label={tr("Descendre {0}", spec.label)} title={tr("Descendre")} disabled={last} onClick={() => onMove(1)}>
                <Icon name="chevronDown" size={15} />
              </button>
              <button type="button" className={`icon-btn${w.size === 2 ? " on" : ""}`} aria-label={w.size === 2 ? tr("Réduire {0} à une colonne", spec.label) : tr("Élargir {0} sur deux colonnes", spec.label)} aria-pressed={w.size === 2} title={w.size === 2 ? tr("Une colonne") : tr("Deux colonnes")} onClick={() => onSize(w.size === 2 ? 1 : 2)}>
                <Icon name={w.size === 2 ? "collapse" : "expand"} size={15} />
              </button>
              <button type="button" className="icon-btn" aria-label={tr("Retirer {0}", spec.label)} title={tr("Retirer")} onClick={onRemove}>
                <Icon name="close" size={15} />
              </button>
            </>
          ) : (
            def.to && (
              <Link href={def.to} className="link-btn">
                {tr("Ouvrir")}{" "}<Icon name="chevronRight" size={12} />
              </Link>
            )
          )}
        </div>
      </div>
      {open && Settings && (
        <div className="wset" role="group" aria-label={tr("Réglages de {0}", spec.label)}>
          <Settings cfg={w.config} set={onChange} />
        </div>
      )}
      <Body cfg={w.config} now={now} />
    </section>
  );
}

/**
 * « Aujourd'hui » en widgets : chacun se charge seul, se filtre (période, modèles, colonnes…) et se range à votre
 * goût. « Personnaliser » ouvre le mode d'édition : ajouter, retirer, ordonner (glisser ou flèches), largeur.
 * La disposition est enregistrée sur le serveur (réglages du profil par défaut) et copiée dans ce navigateur.
 */
export function Today() {
  const [layout, setLayout] = useState<Layout>(() => freshDefault());
  const [loaded, setLoaded] = useState(false);
  const [editing, setEditing] = useState(false);
  const [adding, setAdding] = useState(false);
  const [now, setNow] = useState(() => new Date());
  const [sync, setSync] = useState<SyncState>("idle");
  const conv = useConvState();
  const conn = conv.conn;
  // Modifiée avant que le serveur ait répondu : sa disposition ne doit pas écraser ce que la personne vient de faire.
  const touched = useRef(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  // Le dernier état pas encore envoyé : il part tout de suite quand on quitte la page, au lieu de se perdre avec le délai.
  const pending = useRef<Layout | null>(null);
  const dragging = useRef<string | null>(null);
  const [over, setOver] = useState<string | null>(null);

  useEffect(() => {
    try {
      setLayout(parseLayout(localStorage.getItem(LAYOUT_KEY)));
    } catch {
      /* sans stockage : disposition par défaut pour cet onglet */
    }
    setLoaded(true);
  }, []);
  // La disposition du serveur fait foi (elle suit la personne d'un navigateur à l'autre) ; à défaut on garde la locale
  // et on la lui envoie.
  useEffect(() => {
    if (conn !== "open") return;
    let live = true;
    configDoc()
      .then((doc) => {
        if (!live || touched.current) return;
        const text = layoutTextFromDoc(doc);
        if (text) {
          const remote = parseLayout(text);
          setLayout(remote);
          try {
            localStorage.setItem(LAYOUT_KEY, serialize(remote));
          } catch {
            /* copie locale facultative */
          }
          setSync("saved");
        } else {
          let local: string | null = null;
          try {
            local = localStorage.getItem(LAYOUT_KEY);
          } catch {
            /* rien à envoyer */
          }
          if (local) void putConfig(layoutPatch(parseLayout(local))).then(() => live && setSync("saved")).catch(() => live && setSync("local"));
        }
      })
      .catch(() => live && setSync("local"));
    return () => {
      live = false;
    };
  }, [conn]);
  useEffect(() => {
    const flush = () => {
      if (timer.current) clearTimeout(timer.current);
      timer.current = null;
      const p = pending.current;
      pending.current = null;
      if (p) void putConfig(layoutPatch(p)).catch(() => undefined);
    };
    window.addEventListener("pagehide", flush);
    return () => {
      window.removeEventListener("pagehide", flush);
      flush();
    };
  }, []);
  useEffect(() => {
    const t = setInterval(() => setNow(new Date()), 30_000);
    return () => clearInterval(t);
  }, []);

  const save = (next: Layout) => {
    touched.current = true;
    try {
      localStorage.setItem(LAYOUT_KEY, serialize(next));
    } catch {
      /* le choix vaut pour cet onglet */
    }
    // Une rafale (glisser, flèches, filtres) ne part qu'une fois : le dernier état.
    setSync("saving");
    if (timer.current) clearTimeout(timer.current);
    pending.current = next;
    timer.current = setTimeout(() => {
      pending.current = null;
      putConfig(layoutPatch(next))
        .then(() => setSync("saved"))
        .catch(() => setSync("local"));
    }, 600);
  };
  const update = (f: (l: Layout) => Layout) => {
    const next = f(layout);
    if (next === layout) return;
    setLayout(next);
    save(next);
  };

  const more = addable(layout);
  // Des entrées du journal non vues alors qu'aucun widget Journal n'est affiché : sans ce bandeau, la pastille du menu
  // ne pourrait ni s'expliquer ni s'éteindre.
  const [unseen, setUnseen] = useState(0);
  useEffect(() => {
    const load = () => void listFeed(1).then((f) => setUnseen(f.unseen)).catch(() => undefined);
    load();
    window.addEventListener(FEED_SEEN_EVENT, load);
    return () => window.removeEventListener(FEED_SEEN_EVENT, load);
  }, []);
  const hasFeed = layout.widgets.some((w) => w.type === "feed");
  return (
    <section className="page wide today">
      <header className="page-head">
        <div>
          <h1 className="page-title">{tr("Dashboard")}</h1>
          <div className="muted">
            {longDate(now)}
            {sync === "local" && (
              <span className="small" role="status" title={tr("Le serveur n'a pas enregistré la disposition : elle reste dans ce navigateur.")}>{" "}{tr("· disposition non synchronisée")}</span>
            )}
          </div>
        </div>
        <div className="card-actions">
          {!editing && <Link className="btn" href="/office/" data-tour="office"><Icon name="screen" size={15} />{" "}{tr("Le bureau")}</Link>}
          {editing && (
            <>
              <button type="button" className={`btn${adding ? " on" : ""}`} aria-expanded={adding} onClick={() => setAdding((a) => !a)}>
                <Icon name="plus" size={15} />{" "}{tr("Ajouter un widget")}
              </button>
              <button type="button" className="btn ghost" onClick={() => void askConfirm({ title: tr("Revenir à la disposition d'origine ?"), help: tr("Vos widgets, leur ordre et leurs réglages sont remplacés."), ok: tr("Réinitialiser"), danger: true }).then((ok) => void (ok && update(() => freshDefault())))}>
                {tr("Réinitialiser")}
              </button>
            </>
          )}
          <button
            type="button"
            className={`btn${editing ? " primary" : ""}`}
            aria-pressed={editing}
            onClick={() => {
              setEditing((e) => !e);
              setAdding(false);
            }}
          >
            <Icon name={editing ? "check" : "sliders"} size={15} /> {editing ? tr("Terminer") : tr("Personnaliser")}
          </button>
        </div>
      </header>

      {conv.cards.length > 0 && (
        <Link href="/" className="attn-strip" role="status">
          <Icon name="alert" size={16} />
          <span>
            <b>{conv.cards.length === 1 ? tr("Une demande attend votre réponse") : tr("{0} demandes attendent votre réponse", conv.cards.length)}</b>
          </span>
          <Icon name="chevronRight" size={14} />
        </Link>
      )}

      {loaded && unseen > 0 && !hasFeed && (
        <div className="attn-strip" role="status">
          <Icon name="alert" size={16} />
          <span>
            <b>{trn(unseen, "{0} nouvelle entrée dans le journal", "{0} nouvelles entrées dans le journal")}</b>
          </span>
          <button type="button" className="btn" onClick={() => update((l) => addWidget(l, "feed"))}>
            {tr("Afficher le journal")}
          </button>
          <button type="button" className="btn ghost" onClick={() => void markFeedSeen()}>
            {tr("Tout marquer comme lu")}
          </button>
        </div>
      )}

      {editing && (
        <p className="muted small tw-hint">{tr("Glissez les widgets pour les ordonner.")}{" "}{sync === "saving" ? tr("Enregistrement…") : sync === "local" ? tr("Gardé dans ce navigateur (serveur injoignable).") : tr("Enregistré.")}</p>
      )}

      {editing && adding && (
        <div className="panel tw-gallery" role="group" aria-label={tr("Widgets disponibles")}>
          {SPECS.map((s) => {
            const ok = more.some((m) => m.type === s.type);
            const def = WIDGETS[s.type as WidgetType];
            return (
              <div key={s.type} className="tw-card">
                <div className="tw-card-head">
                  <Icon name={def.icon} size={15} />
                  <b>{s.label}</b>
                </div>
                <p className="muted small">{s.description}</p>
                <button type="button" className="btn" disabled={!ok} onClick={() => update((l) => addWidget(l, s.type))}>
                  {ok ? (
                    <>
                      <Icon name="plus" size={14} />{" "}{tr("Ajouter")}
                    </>
                  ) : (
                    tr("Déjà affiché")
                  )}
                </button>
              </div>
            );
          })}
        </div>
      )}

      {loaded && layout.widgets.length === 0 && (
        <div className="panel tw-empty">
          <p>{tr("Aucun widget pour l'instant.")}</p>
          <button type="button" className="btn primary" onClick={() => (setEditing(true), setAdding(true))}>
            <Icon name="plus" size={15} />{" "}{tr("Ajouter un widget")}
          </button>
        </div>
      )}

      <div className="today-grid">
        {layout.widgets.map((w, i) => (
          <Frame
            key={w.id}
            w={w}
            alone={!editing && !!aloneOnRow(layout.widgets)[i]}
            editing={editing}
            now={now}
            first={i === 0}
            last={i === layout.widgets.length - 1}
            drag={{
              over: over === w.id && dragging.current !== w.id,
              start: () => (dragging.current = w.id),
              end: () => ((dragging.current = null), setOver(null)),
              enter: () => dragging.current && setOver(w.id),
              drop: () => {
                const from = dragging.current;
                dragging.current = null;
                setOver(null);
                if (from) update((l) => moveBefore(l, from, w.id));
              },
            }}
            onChange={(p) => update((l) => setConfig(l, w.id, p))}
            onMove={(d) => update((l) => moveWidget(l, w.id, d))}
            onSize={(s) => update((l) => resizeWidget(l, w.id, s))}
            onRemove={() => update((l) => removeWidget(l, w.id))}
          />
        ))}
      </div>
    </section>
  );
}
