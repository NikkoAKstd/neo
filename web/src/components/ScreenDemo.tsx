"use client";

import { useEffect, useState } from "react";
import { firstChoices, keptSteps, stepText, withImage, type Choice, type DemoList, type DemoStep } from "@/lib/demo";
import { tr, trn } from "@/lib/i18n";
import { errorText, rpc } from "@/lib/rpc";
import type { ScreenApp } from "@/lib/screen";

/** Les programmes du bureau : la personne en ouvre un elle-même. */
export function ScreenApps({ liveId, apps, onOpen, onError }: { liveId: string; apps: ScreenApp[]; onOpen: () => void; onError: (m: string) => void }) {
  const [opening, setOpening] = useState("");
  if (apps.length === 0) return null;
  const open = (app: string) => {
    setOpening(app);
    rpc("computer.open", { session_id: liveId, app })
      .then(onOpen, (e) => onError(errorText(e)))
      .finally(() => setOpening(""));
  };
  return (
    <div className="screen-apps">
      {apps.map((a) => (
        <button key={a.id} type="button" className="btn" title={a.about} disabled={!!opening} aria-busy={opening === a.id} onClick={() => open(a.id)}>
          {opening === a.id ? tr("Ouverture de {0}…", a.name) : a.name}
        </button>
      ))}
    </div>
  );
}

/**
 * La relecture d'une démonstration : la personne retire les étapes inutiles, cache ce qui doit rester chez elle, dit à
 * quoi sert la tâche ; alors seulement le message part à l'agent.
 */
export function ScreenDemo({ liveId, apps, send, onMore, onDone }: { liveId: string; apps: ScreenApp[]; send: (text: string) => Promise<unknown>; onMore: () => void; onDone: () => void }) {
  const [list, setList] = useState<DemoList | null>(null);
  const [choices, setChoices] = useState<Choice[]>([]);
  const [goal, setGoal] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  useEffect(() => {
    let stop = false;
    rpc<DemoList>("computer.demo", { session_id: liveId, op: "list" }).then(
      (l) => {
        if (stop) return;
        setList(l);
        setChoices(firstChoices(l.steps));
      },
      (e) => !stop && setErr(errorText(e)),
    );
    return () => {
      stop = true;
    };
  }, [liveId]);
  const change = (n: number, c: Partial<Choice>) => setChoices((all) => all.map((x, i) => (i === n ? { ...x, ...c } : x)));
  const forget = () => rpc("computer.demo", { session_id: liveId, op: "forget" }).catch(() => undefined);
  const kept = keptSteps(list?.steps ?? [], choices);
  const named = (s: DemoStep): DemoStep => ({ ...s, act: { ...s.act, app: apps.find((a) => a.id === s.act.app)?.name ?? s.act.app } });
  const tell = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setErr("");
    try {
      const { text } = await rpc<{ text: string }>("computer.demo", { session_id: liveId, op: "tell", goal, steps: kept });
      await send(text);
      await forget();
      onDone();
    } catch (x) {
      setErr(errorText(x));
      setBusy(false);
    }
  };
  if (!list) return <p className={err ? "error small" : "muted screen-none"} role={err ? "alert" : "status"}>{err || tr("Chargement…")}</p>;
  return (
    <form className="demo" onSubmit={(e) => void tell(e)}>
      <p className="small muted">{tr("Voici ce que neo a retenu. Rien ne part avant que vous l'envoyiez : retirez ce qui ne sert pas, cachez ce qui doit rester chez vous.")}</p>
      <label className="demo-goal">
        <span>{tr("À quoi sert cette tâche ?")}</span>
        <textarea className="input" rows={2} value={goal} maxLength={1000} onChange={(e) => setGoal(e.target.value)} placeholder={tr("Par exemple : ajouter la ligne de total au tableau des ventes du mois")} />
      </label>
      <ol className="demo-steps">
        {list.steps.map((s, n) => {
          const c = choices[n]!;
          // La fenêtre, seulement quand elle change.
          const where = s.title || s.app;
          const before = list.steps[n - 1];
          const moved = where !== "" && where !== (before && (before.title || before.app));
          return (
            <li key={n} className={c.keep ? "" : "off"}>
              <div className="demo-row">
              <label className="demo-step">
                <input type="checkbox" checked={c.keep} onChange={(e) => change(n, { keep: e.target.checked })} />
                <span>
                  <b>{stepText(named(s), c.hide)}</b>
                  {moved && <span className="small muted">{where}</span>}
                </span>
              </label>
              {s.act.action === "type" && c.keep && (
                <button type="button" className="btn ghost sm" aria-pressed={c.hide} onClick={() => change(n, { hide: !c.hide })}>
                  {c.hide ? tr("Montrer le texte") : tr("Cacher le texte")}
                </button>
              )}
              {s.image && c.keep && (
                <button type="button" className="btn ghost sm" onClick={() => change(n, { image: !withImage(list.steps, choices, n) })}>
                  {withImage(list.steps, choices, n) ? tr("Retirer l'image") : tr("Remettre l'image")}
                </button>
              )}
              </div>
              {s.image && c.keep && c.image === undefined && !withImage(list.steps, choices, n) && <p className="small muted demo-why">{tr("Image retirée : un texte caché ou retiré pourrait s'y lire.")}</p>}
              {/* eslint-disable-next-line @next/next/no-img-element */}
              {s.image && c.keep && withImage(list.steps, choices, n) && <img src={`data:image/jpeg;base64,${s.image}`} alt={tr("L'écran autour du geste")} />}
            </li>
          );
        })}
      </ol>
      {list.steps.length === 0 && <p className="muted">{tr("Aucun geste retenu : prenez la main et faites la tâche.")}</p>}
      {list.left_out > 0 && <p className="small muted">{trn(list.left_out, "{0} geste de plus n'a pas été retenu : la liste est pleine.", "{0} gestes de plus n'ont pas été retenus : la liste est pleine.")}</p>}
      {err && <p className="error small" role="alert">{err}</p>}
      <div className="screen-actions demo-send">
        <button className="btn primary" disabled={busy || kept.length === 0 || !goal.trim()}>{tr("En faire un skill")}</button>
        <button type="button" className="btn" disabled={busy} onClick={onMore}>{tr("Continuer à montrer")}</button>
        <button type="button" className="btn ghost" disabled={busy} onClick={() => void forget().then(onDone)}>{tr("Abandonner")}</button>
      </div>
    </form>
  );
}
