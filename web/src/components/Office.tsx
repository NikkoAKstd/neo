"use client";

import Link from "next/link";
import { useRouter } from "next/navigation";
import { memo, useEffect, useMemo, useState } from "react";
import { fmtDuration } from "@/lib/duration";
import { gateway } from "@/lib/gateway";
import { tr, trn } from "@/lib/i18n";
import { desksOf, doing, officeSummary, workFromRows, type Desk as DeskData, type Mood, type Work } from "@/lib/office";
import { OUTFIT, SKIN, defaultSpec, pixels, type AvatarSpec } from "@/lib/pixels";
import { profiles, type Profile } from "@/lib/settings";
import { useConv } from "@/lib/useConversation";
import { useOpenSession } from "@/lib/useOpenSession";
import { useAvatar } from "./AgentAvatar";
import { useLoad } from "./settings/common";

const EVERY_MS = 2_000;
const MAX_WORKS = 3;
const MAX_HELPERS = 4;

/** Ce que font les agents, relu tant que la page est visible ; `null` : pas encore lu. */
function useWorks(): Work[] | null {
  const [works, setWorks] = useState<Work[] | null>(null);
  useEffect(() => {
    let off = false;
    const read = () => {
      const gw = gateway();
      if (document.hidden || gw.connection !== "open") return;
      gw.call<{ sessions?: unknown }>("session.active_list", {}).then((r) => !off && setWorks(workFromRows(r.sessions)), () => undefined);
    };
    read();
    const t = setInterval(read, EVERY_MS);
    const stop = gateway().onState((s) => s === "open" && read());
    document.addEventListener("visibilitychange", read);
    return () => {
      off = true;
      clearInterval(t);
      stop();
      document.removeEventListener("visibilitychange", read);
    };
  }, []);
  return works;
}

const Sprite = memo(function Sprite({ spec }: { spec: AvatarSpec }) {
  return pixels(spec).map((p) => <rect key={`${p.x},${p.y}`} x={p.x} y={p.y} width="1" height="1" fill={p.c} />);
});

/** Des signes inventés, 3×3 pixels : le code qui tombe sur les écrans. */
const SIGNS = ["M0 0h3v1h-1v2h-1v-2h-1z", "M1 0h1v1h1v1h-1v1h-1v-1h-1v-1h1z", "M0 0h1v3h-1zM2 0h1v2h-1z", "M0 0h3v1h-3zM0 2h3v1h-3z", "M0 1h3v1h-3zM1 2h1v1h-1z", "M0 0h1v1h-1zM2 0h1v3h-2v-1h1z", "M0 0h2v2h1v1h-2v-2h-1z"];

/** Le code qui tombe : des colonnes, chacune à son allure ; il se fige quand personne n'est branché. */
const Rain = memo(function Rain({ x, y, width, height, seed = 0 }: { x: number; y: number; width: number; height: number; seed?: number }) {
  const rows = Math.ceil(height / 4) + 2;
  return (
    <svg x={x} y={y} width={width} height={height} viewBox={`0 0 ${width} ${height}`}>
      {Array.from({ length: Math.floor((width + 1) / 4) }, (_, c) => {
        const k = (c * 5 + seed * 3) % 7;
        const signs = (up: number) => Array.from({ length: rows }, (_, r) => {
          const age = (rows - r + k) % rows;
          return <path key={r} className={age === 0 ? "head" : ""} opacity={age === 0 ? 1 : Math.max(0.16, 0.95 - age * 0.17)} transform={`translate(${c * 4} ${(r - up * rows) * 4})`} d={SIGNS[(r * 3 + c * c * 2 + c + seed) % SIGNS.length]} />;
        });
        return <g key={c} className="rain" style={{ "--fall": `${rows * 4}px`, animationDuration: `${1.8 + k * 0.35}s`, animationDelay: `${-k * 0.6}s` } as React.CSSProperties}>{signs(0)}{signs(1)}</g>;
      })}
    </svg>
  );
});

/** Le câble, du plafond à la nuque quand l'agent est branché ; sinon il pend, la fiche en bas. */
const PLUGGED = "M9 0V8H5V19H12V13H19";

/**
 * Un siège du vaisseau. Au travail, l'agent est branché : yeux fermés, le code défile sur son écran. Libre, il est
 * débranché et réveillé, sa tasse à portée. 72×60 pixels.
 */
function Scene({ name, mood, helpers }: { name: string; mood: Mood; helpers: number }) {
  const spec = useAvatar(name);
  const shown = useMemo<AvatarSpec>(() => (mood === "working" ? { ...spec, face: "calm" } : mood === "waiting" ? { ...spec, face: "surprised" } : spec.face === "calm" ? { ...spec, face: "smile" } : spec), [spec, mood]);
  const [skin, outfit] = [SKIN[spec.skin], OUTFIT[spec.outfit]];
  const on = mood !== "idle";
  return (
    <svg className={`seat-scene ${mood}`} viewBox="0 0 72 60" shapeRendering="crispEdges" aria-hidden="true">
      <rect className="seat-shadow" x="12" y="56" width="48" height="3" />
      {/* Le pied, le dossier et ses boudins */}
      <path className="seat-steel" d="M33 46h6v8h9v3h-24v-3h9z" />
      <path className="seat-edge" d="M25 2h22v2h4v5h3v31h-36v-31h3v-5h4z" />
      <path className="seat-hide" d="M26 4h20v2h3v5h3v27h-32v-27h3v-5h3z" />
      <path className="seat-seam" d="M23 11h1v27h-1zM48 11h1v27h-1zM20 17h3v1h-3zM49 17h3v1h-3zM20 24h3v1h-3zM49 24h3v1h-3zM20 31h3v1h-3zM49 31h3v1h-3z" />
      {on && <path className="seat-glow" d="M18 9h1v31h-1zM53 9h1v31h-1z" />}
      <g transform="translate(24 6)"><Sprite spec={shown} /></g>
      {/* Le corps, allongé : torse, jambes, bottes sur le repose-pied */}
      <rect x="29" y="30" width="14" height="9" fill={outfit} />
      <path className="seat-fold" d="M29 38h14v1h-14z" />
      <path className="seat-legs" d="M29 39h6v10h-6zM37 39h6v10h-6z" />
      <path className="seat-boots" d="M28 49h7v4h-7zM37 49h7v4h-7z" />
      <rect className="seat-steel" x="26" y="53" width="20" height="2" />
      {/* Les accoudoirs, les bras posés dessus */}
      <path className="seat-steel" d="M15 35h9v3h-3v8h-3v-8h-3zM48 35h9v3h-3v8h-3v-8h-3z" />
      <path d="M25 30h4v4h-2v1h-5v-3h3z" fill={outfit} /><rect x="18" y="32" width="4" height="3" fill={skin} />
      {mood === "waiting" ? (
        <g className="seat-hand"><path d="M43 30h6v-10h4v13h-10z" fill={outfit} /><rect x="49" y="16" width="4" height="4" fill={skin} /></g>
      ) : (
        <><path d="M43 30h4v2h3v3h-5v-1h-2z" fill={outfit} /><rect x="50" y="32" width="4" height="3" fill={skin} /></>
      )}
      {/* Le câble */}
      <rect className="seat-steel" x="5" y="0" width="9" height="3" />
      {on ? (
        <g className="seat-cable">
          <path className="sheath" d={PLUGGED} /><path className="wire" d={PLUGGED} /><path className="pulse" d={PLUGGED} />
          <path className="plug" d="M17 11h5v4h-5z" /><path className="plug-light" d="M22 12h2v2h-2z" />
        </g>
      ) : (
        <g className="seat-cable loose"><path className="sheath" d="M9 0V20" /><path className="wire" d="M9 0V20" /><path className="plug" d="M7 20h4v4h-4zM8 24h2v4h-2z" /></g>
      )}
      {!on && <g className="seat-mug"><path d="M59 31h4v4h-4zM63 32h1v2h-1z" /><rect className="seat-steel" x="57" y="35" width="9" height="1" /></g>}
      {/* L'écran, au bout de son bras */}
      <path className="seat-steel" d="M63 0h2v6h-2z" />
      <rect className="seat-steel" x="56" y="5" width="18" height="15" />
      <g className={`seat-screen ${mood}`}>
        <rect className="glass" x="57" y="6" width="16" height="13" />
        {mood === "working" && <Rain x={58} y={6} width={15} height={13} seed={name.length} />}
        {mood === "waiting" && <path className="mark" d="M64 8h2v6h-2zM64 15h2v2h-2z" />}
        {mood === "idle" && <rect className="cursor" x="59" y="8" width="2" height="2" />}
      </g>
      {Array.from({ length: Math.min(helpers, MAX_HELPERS) }, (_, i) => (
        <g key={i} className="seat-helper" style={{ animationDelay: `${i * -170}ms` }}><g transform={`translate(${[1, 13, 47, 59][i]} 45) scale(.5)`}><Sprite spec={defaultSpec(`${name}-${i}`)} /></g></g>
      ))}
    </svg>
  );
}

function Desk({ desk, now }: { desk: DeskData; now: number }) {
  const conv = useConv();
  const router = useRouter();
  const open = useOpenSession();
  const first = desk.works[0];
  const more = desk.works.length - MAX_WORKS;
  return (
    <li className={`desk ${desk.mood}`}>
      <p className="desk-say">{first && <span>{doing(first)}</span>}</p>
      <Scene name={desk.name} mood={desk.mood} helpers={desk.helpers} />
      <h2>{desk.label}</h2>
      {desk.works.slice(0, MAX_WORKS).map((w) => (
        <button key={w.id} type="button" className="desk-work" onClick={() => open(w)}>
          <span>{w.title.trim() || tr("Sans titre")}</span>
          <small>{w !== first && w.waiting ? doing(w) : w.since > 0 ? fmtDuration(now / 1000 - w.since) : ""}</small>
        </button>
      ))}
      {more > 0 && <p className="desk-note">{trn(more, "et {0} autre conversation", "et {0} autres conversations")}</p>}
      {desk.helpers > 0 && <p className="desk-note">{trn(desk.helpers, "{0} sous-agent l'aide", "{0} sous-agents l'aident")}</p>}
      {!first && (
        <button type="button" className="desk-work free" onClick={() => { conv.startDraft({ profile: desk.name }); router.push("/"); }}>{tr("Débranché : lui confier un travail")}</button>
      )}
    </li>
  );
}

/** Chaque chiffre : cinq rangées de trois points. */
const DIGITS = ["75557", "26227", "71747", "71717", "55711", "74717", "74757", "71111", "75757", "75717"];

/** L'heure, en segments de pixels. */
function Clock({ at, x, y }: { at: Date; x: number; y: number }) {
  const [h, m] = [at.getHours(), at.getMinutes()].map((n) => String(n).padStart(2, "0"));
  return (
    <g className="ship-clock" transform={`translate(${x} ${y})`}>
      {[...`${h}${m}`].map((d, i) => [...DIGITS[Number(d)]!].map((row, r) => [0, 1, 2].map((c) => Number(row) & (4 >> c) ? <rect key={`${i}${r}${c}`} x={i * 4 + (i > 1 ? 2 : 0) + c} y={r} width="1" height="1" /> : null)))}
      <path d="M8 1h1v1h-1zM8 3h1v1h-1z" />
    </g>
  );
}

/** La coque : ses membrures, ses tuyaux, et au milieu les écrans de l'opérateur, qui suit les agents branchés. 360×44 pixels. */
function Hull({ at, mood }: { at: Date; mood: Mood }) {
  return (
    <svg className={`ship-hull ${mood}`} viewBox="0 0 360 44" preserveAspectRatio="xMidYMax slice" shapeRendering="crispEdges" aria-hidden="true">
      {[0, 60, 240, 300].map((x) => <path key={x} className="plate" d={`M${x + 8} 12h50v24h-50z`} />)}
      <path className="pipe a" d="M0 2h360v3h-360z" /><path className="pipe b" d="M0 7h360v2h-360z" />
      <path className="pipe c" d="M0 39h360v5h-360z" />
      {[0, 60, 120, 234, 294, 354].map((x) => (
        <g key={x}><rect className="rib" x={x} width="6" height="44" /><rect className="rib-light" x={x} width="1" height="44" />{[4, 16, 28, 40].map((y) => <rect key={y} className="rivet" x={x + 3} y={y} width="1" height="1" />)}</g>
      ))}
      {/* Une écoutille de chaque côté */}
      {[93, 267].map((x) => (
        <g key={x} transform={`translate(${x} 24)`} shapeRendering="auto"><circle className="rib" r="12" /><circle className="hatch" r="10" /><circle className="wheel" r="5" /><path className="wheel" d="M-5 0H5M0 -5V5" /></g>
      ))}
      {/* Des cadrans, des vannes */}
      {[22, 326].map((x) => (
        <g key={x}>{[0, 13].map((d) => <g key={d} transform={`translate(${x + d - 6} 20)`}><rect className="rib" width="9" height="9" /><rect className="dial" x="1" y="1" width="7" height="7" /><path className="needle" d={d ? "M4 4h1v3h-1zM3 3h1v1h-1z" : "M4 4h1v3h-1zM5 3h1v1h-1z"} /></g>)}<path className="vent" d={`M${x - 6} 31h22v1h-22zM${x - 6} 33h22v1h-22z`} /></g>
      ))}
      <g className="hang"><path d="M66 9C74 22 86 14 92 9M126 9C130 15 138 13 142 9M214 9C220 16 228 12 234 9M268 9C276 20 288 16 294 9" /></g>
      {/* Le poste de l'opérateur */}
      {[[129, 14, 18], [150, 11, 18], [171, 10, 18], [192, 11, 18], [213, 14, 18]].map(([x, y, w], i) => (
        <g key={x}><rect className="bezel" x={x! - 1} y={y! - 1} width={w! + 2} height="17" /><rect className="glass" x={x} y={y} width={w} height="15" /><Rain x={x! + 1} y={y!} width={15} height={15} seed={i + 1} /></g>
      ))}
      <path className="desk" d="M126 33h108v4h4v7h-116v-7h4z" /><path className="rib-light" d="M126 33h108v1h-108z" />
      <Clock at={at} x={171} y={37} />
      {[130, 136, 142, 148, 154, 200, 206, 212, 218, 224].map((x, i) => <rect key={x} className={`key k${i % 3}`} x={x} y={i % 2 ? 40 : 37} width="3" height="2" />)}
      {[112, 246].map((x) => <g key={x}><rect className="lamp" x={x} y="10" width="4" height="4" /><rect className="rib" x={x - 1} y="9" width="6" height="1" /></g>)}
    </svg>
  );
}

/** « Le bureau » : ses agents en pixel art, dans leur siège, branchés ou non, en direct. */
export function Office() {
  const agents = useLoad<Profile[]>(profiles);
  const works = useWorks();
  const desks = useMemo(() => desksOf(agents.data ?? [], works ?? []), [agents.data, works]);
  const [now, setNow] = useState<number | null>(null);
  useEffect(() => {
    setNow(Date.now());
    const t = setInterval(() => !document.hidden && setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, []);
  const ready = !!agents.data && !!works && now !== null;
  return (
    <section className="page wide office-page">
      <header className="page-head">
        <div>
          <h1 className="page-title">{tr("Le bureau")}</h1>
          <p className="muted" role="status">{ready ? officeSummary(desks) : tr("Chargement…")}</p>
        </div>
        <div className="card-actions"><Link className="btn" href="/settings/?tab=profiles">{tr("Modifier les agents")}</Link></div>
      </header>
      {agents.err && <p className="error" role="alert">{agents.err}</p>}
      <div className="office">
        {now !== null && <Hull at={new Date(now)} mood={desks.some((d) => d.mood === "waiting") ? "waiting" : desks.some((d) => d.mood === "working") ? "working" : "idle"} />}
        <ul className="office-floor">{ready && desks.map((d) => <Desk key={d.name} desk={d} now={now} />)}</ul>
      </div>
    </section>
  );
}
