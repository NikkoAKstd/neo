"use client";

import { useState } from "react";
import { askConfirm, askText } from "../Dialogs";
import { DocPanel } from "../Doc";
import { Menu } from "../Menu";
import { tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { customCommands, deleteCommand, saveCommand } from "@/lib/settings";
import { commandNameError } from "@/lib/slash";
import { Err, reveal, useLoad } from "./common";
import { Info } from "../Info";

/** Le texte de départ d'une commande : une description, un argument, une consigne à remplacer. */
const starter = () => `---\ndescription: ${tr("Résumer un sujet en cinq points")}\nargument-hint: ${tr("<sujet>")}\n---\n${tr("Résume $ARGUMENTS en cinq points, avec les sources.")}\n`;

/** Les commandes personnalisées : un texte par commande, appelé par `/nom` partout (web, terminal, éditeurs). */
export function CommandsPanel() {
  const list = useLoad(customCommands);
  const [open, setOpen] = useState<{ name: string; text: string; saved: string } | null>(null);
  const [err, setErr] = useState("");
  const commands = list.data?.commands ?? [];
  const fail = (e: unknown) => setErr(errorText(e));

  const dirty = !!open && open.text !== open.saved;
  const leave = async () => !dirty || (await askConfirm({ title: tr("Abandonner les modifications de /{0} ?", open.name), ok: tr("Abandonner"), danger: true }));
  const show = async (name: string, text: string, saved = text) => {
    if (await leave()) setOpen({ name, text, saved });
  };
  const add = async () => {
    const name = await askText({
      title: tr("Nouvelle commande"),
      label: tr("Nom"),
      help: tr("Lettres minuscules, chiffres et tirets : « résumé » s'écrit resume et s'appelle par /resume."),
      check: (v) => commandNameError(v.trim(), commands.map((c) => c.name)),
    });
    if (name) await show(name.trim(), starter(), "");
  };
  const save = () => {
    if (!open) return;
    saveCommand(open.name, open.text)
      .then(() => {
        setErr("");
        setOpen(null);
        list.reload();
      })
      .catch(fail);
  };
  const remove = async (name: string) => {
    if (!(await askConfirm({ title: tr("Supprimer la commande /{0} ?", name), ok: tr("Supprimer"), danger: true }))) return;
    deleteCommand(name)
      .then(() => {
        if (open?.name === name) setOpen(null);
        list.reload();
      })
      .catch(fail);
  };

  return (
    <>
      <Err text={err || list.err} />
      <section className="panel form">
        <div className="card-title">{tr("Commandes personnalisées ({0})", commands.length)} <Info>{tr("Une consigne que vous répétez devient une commande : tapez son nom après « / » dans le chat, le terminal ou l'éditeur. $ARGUMENTS reçoit ce qui suit le nom, $1 à $9 ses mots.")}</Info></div>
        <ul className="rows">
          {commands.map((c) => (
            <li key={c.name}>
              <button className="row-main" onClick={() => void show(c.name, c.text)}>
                <span>
                  <b>/{c.name}</b> {c.hint && <span className="muted small">{c.hint}</span>}
                </span>
                <span className="muted small clamp">{c.description}</span>
              </button>
              <Menu label={tr("Actions de la commande {0}", c.name)} items={[{ label: tr("Supprimer"), icon: "trash", danger: true, onSelect: () => void remove(c.name) }]} />
            </li>
          ))}
          {(list.data?.refused ?? []).map((r) => (
            <li key={`refused:${r.name}`}>
              <div className="row-main static">
                <span>
                  <b>{r.name}.md</b> <span className="badge warn">{tr("ignoré")}</span>
                </span>
                <span className="muted small">{r.reason}</span>
              </div>
            </li>
          ))}
        </ul>
        <div className="card-actions">
          <button type="button" className="btn" onClick={() => void add()}>
            {tr("Nouvelle commande")}
          </button>
        </div>
      </section>
      {open && (
        <div key={open.name} ref={reveal}>
          <DocPanel
            label={tr("Commande {0}", open.name)}
            title={`/${open.name}`}
            path={`${open.name}.md`}
            startEditing
            rows={10}
            value={open.text}
            dirty={dirty}
            onChange={(text) => setOpen({ ...open, text })}
            actions={
              <>
                <button type="button" className="btn ghost" onClick={() => void leave().then((ok) => ok && setOpen(null))}>
                  {tr("Fermer")}
                </button>
                <button type="button" className="btn primary" disabled={!dirty || !open.text.trim()} onClick={save}>
                  {tr("Enregistrer")}
                </button>
              </>
            }
          />
        </div>
      )}
    </>
  );
}
