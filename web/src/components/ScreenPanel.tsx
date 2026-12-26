"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { tr, trn } from "@/lib/i18n";
import { errorText, rpc } from "@/lib/rpc";
import { enqueue, keyAction, toScreen, type ScreenAction, type ScreenApp, type ScreenFrame } from "@/lib/screen";
import { Icon } from "./Icon";
import { ScreenApps, ScreenDemo } from "./ScreenDemo";

/** Entre deux regards : vif quand la personne tient la souris ou que l'agent travaille, lent sinon. */
const LOOK_MS = { mine: 200, busy: 700, idle: 2500 };
/** En dessous, un appui qui bouge reste un clic. */
const DRAG_PX = 6;

/**
 * Le bureau de l'agent, en direct. La personne peut prendre la souris et le clavier (l'agent attend), les rendre, ou
 * tout fermer. Elle peut aussi y montrer une tâche (`show` : tout de suite), dont l'agent fait un skill (`send`).
 */
export function ScreenPanel({ liveId, running, onClose, apps, show, send: tell }: { liveId: string; running: boolean; onClose: () => void; apps: ScreenApp[]; show: boolean; send: (text: string) => Promise<unknown> }) {
  const [frame, setFrame] = useState<ScreenFrame | null>(null);
  const [image, setImage] = useState("");
  const [err, setErr] = useState("");
  const [wide, setWide] = useState(false);
  const [text, setText] = useState("");
  const [review, setReview] = useState(false);
  const view = useRef<HTMLDivElement>(null);
  // Le clavier passe par un vrai champ, invisible : sans lui, un accent composé (^ puis e) ou un clavier virtuel
  // écrirait dans le dernier champ de la page, le message à l'agent.
  const keys = useRef<HTMLTextAreaElement>(null);
  const seen = useRef<string | undefined>(undefined);
  const wake = useRef<() => void>(() => {});
  const mine = !!frame?.mine;
  const pace = mine ? LOOK_MS.mine : running ? LOOK_MS.busy : LOOK_MS.idle;
  // Change quand la main change : un regard parti avant dirait encore qui l'avait.
  const hands = useRef(0);
  const paceRef = useRef(pace);
  paceRef.current = pace;

  // Un regard après l'autre : jamais deux en même temps, et aucun quand la page est cachée.
  useEffect(() => {
    let stop = false;
    seen.current = undefined;
    setFrame(null);
    setImage("");
    const loop = async () => {
      while (!stop) {
        if (!document.hidden) {
          try {
            const then = hands.current;
            const f = await rpc<ScreenFrame>("computer.frame", { session_id: liveId, ...(seen.current ? { seen: seen.current } : {}) });
            if (stop) return;
            setErr("");
            setFrame((was) => (then === hands.current ? f : { ...f, mine: was?.mine, holder: was?.holder }));
            seen.current = f.open ? f.tag : undefined;
            if (f.image) setImage(`data:image/jpeg;base64,${f.image}`);
            else if (!f.open) setImage("");
          } catch (e) {
            if (stop) return;
            setErr(errorText(e));
          }
        }
        await new Promise<void>((r) => {
          const t = setTimeout(r, paceRef.current);
          wake.current = () => {
            clearTimeout(t);
            r();
          };
        });
      }
    };
    void loop();
    return () => {
      stop = true;
      wake.current();
    };
  }, [liveId]);
  // Un tour qui commence, ou la main prise : regarder tout de suite.
  useEffect(() => wake.current(), [pace]);

  // Les gestes partent un par un, dans l'ordre.
  const queue = useRef<ScreenAction[]>([]);
  const sending = useRef(false);
  const send = useCallback(
    async (a: ScreenAction) => {
      queue.current = enqueue(queue.current, a);
      if (sending.current) return;
      sending.current = true;
      try {
        while (queue.current.length > 0) {
          const [next, ...rest] = queue.current;
          queue.current = rest;
          await rpc("computer.input", { session_id: liveId, action: next });
          wake.current();
        }
      } catch (e) {
        queue.current = [];
        setErr(errorText(e));
      } finally {
        sending.current = false;
      }
    },
    [liveId],
  );

  const control = useCallback(
    (take: boolean) => {
      rpc("computer.control", { session_id: liveId, take })
        .then(() => {
          hands.current++;
          setErr("");
          setFrame((f) => (f ? { ...f, mine: take, holder: take ? f.holder : null } : f));
        })
        .catch((e) => setErr(errorText(e)));
    },
    [liveId],
  );
  // Une démonstration : la main est à la personne, le serveur retient ses gestes ; elle les relit avant tout envoi.
  const showing = frame?.demo ?? null;
  const startDemo = useCallback(() => {
    rpc("computer.demo", { session_id: liveId, op: "start" })
      .then(() => {
        hands.current++;
        setErr("");
        setFrame((f) => (f ? { ...f, mine: true, demo: 0 } : f));
        wake.current();
      })
      .catch((e) => setErr(errorText(e)));
  }, [liveId]);
  const started = useRef(false);
  useEffect(() => {
    if (!show || started.current || !frame) return;
    started.current = true;
    if (showing === null) startDemo();
  }, [show, frame, showing, startDemo]);
  const endDemo = () => {
    control(false);
    setReview(true);
  };
  const dropDemo = () => {
    control(false);
    void rpc("computer.demo", { session_id: liveId, op: "forget" }).then(() => setFrame((f) => (f ? { ...f, demo: null } : f)), (e) => setErr(errorText(e)));
  };

  // Au doigt, le clavier ne s'ouvre pas à chaque toucher : le champ sous l'écran sert à écrire.
  const typeHere = () => {
    if (!window.matchMedia("(pointer: coarse)").matches) keys.current?.focus();
  };
  useEffect(() => {
    if (mine) typeHere();
  }, [mine]);
  // Fermer le volet rend la main : l'agent n'attend pas quelqu'un qui est parti.
  const holding = useRef(false);
  holding.current = mine;
  useEffect(
    () => () => {
      if (holding.current) void rpc("computer.control", { session_id: liveId, take: false }).catch(() => undefined);
    },
    [liveId],
  );

  const size = frame?.size ?? [1280, 800];
  const point = (e: { clientX: number; clientY: number }) => toScreen(e.clientX, e.clientY, view.current!.getBoundingClientRect(), size);
  const press = useRef<{ x: number; y: number; at: [number, number] } | null>(null);
  const down = (e: React.PointerEvent) => {
    if (!mine) return;
    e.preventDefault();
    typeHere();
    view.current?.setPointerCapture(e.pointerId);
    press.current = { x: e.clientX, y: e.clientY, at: point(e) };
  };
  const up = (e: React.PointerEvent) => {
    const p = press.current;
    press.current = null;
    if (!mine || !p) return;
    const [x, y] = p.at;
    if (e.button === 0 && Math.hypot(e.clientX - p.x, e.clientY - p.y) > DRAG_PX) {
      const [to_x, to_y] = point(e);
      void send({ action: "drag", x, y, to_x, to_y });
      return;
    }
    const button = e.button === 1 ? "middle" : e.button === 2 ? "right" : "left";
    void send({ action: "click", x, y, button });
  };
  // `wheel` : posé à la main, pour retenir le défilement de la page.
  useEffect(() => {
    const el = view.current;
    if (!el || !mine) return;
    const rest = { x: 0, y: 0 };
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const unit = e.deltaMode === 0 ? 80 : 1;
      rest.x += e.deltaX / unit;
      rest.y += e.deltaY / unit;
      const vertical = Math.abs(rest.y) >= Math.abs(rest.x);
      const n = Math.trunc(vertical ? rest.y : rest.x);
      if (n === 0) return;
      rest.x = rest.y = 0;
      const [x, y] = toScreen(e.clientX, e.clientY, el.getBoundingClientRect(), size);
      const direction = vertical ? (n > 0 ? "down" : "up") : n > 0 ? "right" : "left";
      void send({ action: "scroll", x, y, direction, amount: Math.min(30, Math.abs(n)) });
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mine, send, size[0], size[1]]);

  const onKey = (e: React.KeyboardEvent) => {
    // Une composition en cours (accent, chinois…) finit dans `written`.
    if (e.nativeEvent.isComposing) return;
    const a = keyAction({ key: e.key, ctrlKey: e.ctrlKey, altKey: e.altKey, shiftKey: e.shiftKey, metaKey: e.metaKey, altGraph: e.getModifierState("AltGraph") });
    e.stopPropagation();
    if (a?.action !== "key") return;
    e.preventDefault();
    void send(a);
  };
  const written = () => {
    const t = keys.current?.value;
    if (!t) return;
    keys.current!.value = "";
    void send({ action: "type", text: t.slice(0, 5000) });
  };

  const open = !!frame?.open;
  const front = frame?.windows?.find((w) => w.front);
  const other = open && !mine && frame?.holder ? frame.holder : "";
  return (
    <aside className={`ws-panel screen-panel${wide ? " wide" : ""}`} aria-label={tr("Écran de l'agent")}>
      <div className="ws-head">
        <div className="ws-title" title={front?.title}>
          <Icon name="screen" size={16} /> <span>{front ? front.title || front.app : tr("Écran de l'agent")}</span>
        </div>
        <button
          type="button"
          className={`icon-btn${wide ? " on" : ""}`}
          aria-label={wide ? tr("Réduire le volet") : tr("Agrandir le volet")}
          aria-pressed={wide}
          title={wide ? tr("Réduire le volet") : tr("Agrandir le volet")}
          onClick={() => setWide((w) => !w)}
        >
          <Icon name={wide ? "collapse" : "expand"} size={16} />
        </button>
        <button type="button" className="icon-btn" aria-label={tr("Fermer le volet")} onClick={onClose}>
          <Icon name="close" size={16} />
        </button>
      </div>
      {review ? (
        <div className="screen-body">
          <ScreenDemo
            liveId={liveId}
            apps={apps}
            send={tell}
            onMore={() => {
              setReview(false);
              control(true);
            }}
            onDone={() => {
              setReview(false);
              setFrame((f) => (f ? { ...f, demo: null } : f));
            }}
          />
        </div>
      ) : (
      <div className="screen-body">
        {showing !== null && !open && <p className="screen-none">{tr("Ouvrez un programme, puis faites la tâche comme d'habitude : neo retient vos gestes.")}</p>}
        {open && image ? (
          <div
            ref={view}
            className={`screen-view${mine ? " mine" : ""}`}
            style={{ aspectRatio: `${size[0]} / ${size[1]}` }}
            onPointerDown={down}
            onPointerUp={up}
            onPointerCancel={() => (press.current = null)}
            onContextMenu={(e) => mine && e.preventDefault()}
          >
            {/* eslint-disable-next-line @next/next/no-img-element */}
            <img src={image} alt={tr("Écran de l'agent")} draggable={false} />
            {mine && (
              <textarea
                ref={keys}
                className="screen-keys"
                aria-label={tr("Clavier de l'écran de l'agent")}
                autoCapitalize="off"
                autoComplete="off"
                autoCorrect="off"
                spellCheck={false}
                onKeyDown={onKey}
                onInput={(e) => !(e.nativeEvent as InputEvent).isComposing && written()}
                onCompositionEnd={written}
              />
            )}
            {!mine && frame?.pointer && (
              <svg className="screen-pointer" style={{ left: `${(frame.pointer[0] / size[0]) * 100}%`, top: `${(frame.pointer[1] / size[1]) * 100}%` }} viewBox="0 0 16 16" aria-hidden>
                <path d="M1 1v12l3.4-3L7 15l2.4-1.1L7 9.300H12z" />
              </svg>
            )}
          </div>
        ) : showing !== null ? null : (
          <p className="muted screen-none">
            {frame && !frame.open
              ? tr("Aucun écran ouvert. L'agent en ouvre un quand il lance un programme.")
              : tr("Chargement…")}
          </p>
        )}
        {frame && !open && <ScreenApps liveId={liveId} apps={apps} onOpen={() => { hands.current++; wake.current(); }} onError={setErr} />}
        {showing !== null && (
          <div className="demo-bar">
            <p role="status">
              <span className="demo-dot" aria-hidden /> {showing === 0 ? tr("neo vous regarde faire.") : trn(showing, "neo vous regarde faire : {0} geste retenu.", "neo vous regarde faire : {0} gestes retenus.")}
            </p>
            <div className="screen-actions">
              <button type="button" className="btn primary" disabled={showing === 0} onClick={endDemo}>{tr("J'ai fini")}</button>
              <button type="button" className="btn ghost" onClick={dropDemo}>{tr("Abandonner")}</button>
            </div>
          </div>
        )}
        {open && (
          <div className="screen-bar">
            {(showing === null || !mine) && <p className="small muted" role="status">
              {mine
                ? tr("Vous avez la souris et le clavier. L'agent attend.")
                : other
                  ? tr("{0} a la souris et le clavier. L'agent attend.", other)
                  : running
                    ? tr("L'agent travaille sur cet écran.")
                    : tr("L'agent ne fait rien sur cet écran pour l'instant.")}
            </p>}
            <div className="screen-actions">
              {mine ? showing === null && (
                <button type="button" className="btn primary" onClick={() => control(false)}>{tr("Rendre la main")}</button>
              ) : (
                <button type="button" className="btn" disabled={!!other} onClick={() => control(true)}>{tr("Prendre la main")}</button>
              )}
              {showing === null && (
                <button type="button" className="btn" disabled={!!other || running} title={tr("Faites la tâche vous-même : neo retient vos gestes et en fait un skill.")} onClick={startDemo}>
                  {tr("Montrer une tâche")}
                </button>
              )}
              <button
                type="button"
                className="btn ghost"
                title={tr("Ferme tous ses programmes ; ce qui n'est pas enregistré est perdu.")}
                onClick={() => void rpc("computer.close", { session_id: liveId }).then(() => wake.current(), (e) => setErr(errorText(e)))}
              >
                {tr("Fermer l'écran")}
              </button>
            </div>
            {mine && (
              <form
                className="screen-type"
                onSubmit={(e) => {
                  e.preventDefault();
                  if (text) void send({ action: "type", text });
                  else void send({ action: "key", keys: "Enter" });
                  setText("");
                }}
              >
                <input className="input" value={text} onChange={(e) => setText(e.target.value)} placeholder={tr("Écrire sur l'écran…")} aria-label={tr("Texte à écrire sur l'écran")} autoComplete="off" />
                <button className="btn">{text ? tr("Écrire") : tr("Touche Entrée")}</button>
              </form>
            )}
          </div>
        )}
        {err && <p className="error small" role="alert">{err}</p>}
      </div>
      )}
    </aside>
  );
}
