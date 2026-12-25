"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { type Item } from "@/lib/conversation";
import { tr } from "@/lib/i18n";
import { errorText } from "@/lib/rpc";
import { transcribe } from "@/lib/voice";
import { sayable } from "@/lib/voiceChat";
import { keepAwake, micError, openMic, Voice, voiceConfig, type Mic } from "@/lib/voiceTalk";
import { Icon } from "./Icon";
import { Info } from "./Info";

type Phase = "opening" | "listening" | "hearing" | "writing" | "thinking" | "speaking" | "card";

/** Une réponse plus longue n'est pas lue jusqu'au bout : elle est à l'écran. */
const SAID_MAX = 1500;
/** Sans un mot pendant ce temps, le micro se ferme. */
const SILENCE_MS = 3 * 60_000;

const LABEL: Record<Phase, string> = {
  opening: tr("Ouverture du micro…"),
  listening: tr("Je vous écoute"),
  hearing: tr("Je vous écoute…"),
  writing: tr("Transcription…"),
  thinking: tr("Réflexion…"),
  speaking: tr("Touchez pour couper"),
  card: tr("Votre décision est attendue à l'écran"),
};

/** Le tour en cours : ce qui a déjà été dit de chacune de ses réponses (par rang : une reconnexion change les identifiants). */
type Turn = { asked: number; said: number[]; chars: number; ran: boolean; quiet: boolean; card: boolean };

/** Les réponses qui suivent le dernier message, et combien de messages la personne a envoyés. */
function lastTurn(items: Item[]): { asked: number; answers: Extract<Item, { kind: "assistant" }>[] } {
  let asked = 0;
  let answers: Extract<Item, { kind: "assistant" }>[] = [];
  for (const i of items) {
    if (i.kind === "user") {
      asked++;
      answers = [];
    } else if (i.kind === "assistant") answers.push(i);
  }
  return { asked, answers };
}

/**
 * La conversation vocale, à la place de la saisie : on parle, la phrase part à la fin du silence, la réponse est lue
 * pendant qu'elle s'écrit, puis on écoute de nouveau. Une autorisation se donne toujours à l'écran, jamais à la voix.
 */
export function VoiceChat({ items, running, waiting, send, interrupt, onError, onClose }: { items: Item[]; running: boolean; /** Une carte (accord, question, plan) attend. */ waiting: boolean; send: (text: string) => Promise<unknown>; interrupt: () => void; onError: (m: string) => void; onClose: () => void }) {
  const [phase, setPhase] = useState<Phase>("opening");
  const [talking, setTalking] = useState(false);
  const mic = useRef<Mic | null>(null);
  const voice = useRef<Voice | null>(null);
  const turn = useRef<Turn | null>(null);
  const orb = useRef<HTMLButtonElement>(null);
  const alive = useRef(true);
  const latest = useRef({ items, send, onError, onClose });
  latest.current = { items, send, onError, onClose };

  const listen = useCallback(async () => {
    turn.current = null;
    const quiet = setTimeout(() => {
      latest.current.onError(tr("Micro coupé après 3 minutes de silence."));
      latest.current.onClose();
    }, SILENCE_MS);
    try {
      for (;;) {
        setPhase("listening");
        const said = await mic.current?.phrase({
          level: (v) => orb.current?.style.setProperty("--level", Math.min(1, v * 8).toFixed(2)),
          start: () => (clearTimeout(quiet), setPhase("hearing")),
        });
        if (!alive.current || !said) return;
        setPhase("writing");
        const text = await transcribe(said);
        if (!alive.current) return;
        if (!text) continue;
        turn.current = { asked: lastTurn(latest.current.items).asked, said: [], chars: 0, ran: false, quiet: false, card: false };
        setPhase("thinking");
        await latest.current.send(text);
        return;
      }
    } catch (e) {
      if (!alive.current) return;
      latest.current.onError(errorText(e));
      latest.current.onClose();
    } finally {
      clearTimeout(quiet);
    }
  }, []);

  useEffect(() => {
    alive.current = true;
    // Créé dans la foulée du clic : c'est ce qui donne le droit de jouer du son.
    const sound = new AudioContext();
    const awake = keepAwake();
    void (async () => {
      try {
        const [m, c] = await Promise.all([openMic(sound), voiceConfig()]);
        if (!alive.current) return m.close();
        mic.current = m;
        void sound.resume();
        voice.current = new Voice(sound, c.tts_ready === true, setTalking, (e) => latest.current.onError(tr("Voix du serveur indisponible, celle du navigateur prend la suite : {0}", errorText(e))));
        void listen();
      } catch {
        if (!alive.current) return;
        latest.current.onError(micError());
        latest.current.onClose();
      }
    })();
    return () => {
      alive.current = false;
      mic.current?.close();
      voice.current?.hush();
      mic.current = voice.current = null;
      awake();
      void sound.close();
    };
  }, [listen]);

  // La réponse, dite à mesure ; puis, tout dit et le tour fini, on écoute de nouveau.
  useEffect(() => {
    const t = turn.current;
    const v = voice.current;
    if (!t || !v) return;
    if (running) t.ran = true;
    const over = t.ran && !running;
    const now = lastTurn(items);
    for (const [k, a] of (now.asked > t.asked ? now.answers : []).entries()) {
      if (t.quiet) break;
      const { say, at } = sayable(a.text, t.said[k] ?? 0, over || !a.streaming);
      t.said[k] = at;
      for (const s of say) {
        if (t.chars > SAID_MAX) {
          v.say(tr("La suite est à l'écran."));
          t.quiet = true;
          break;
        }
        t.chars += s.length;
        v.say(s);
      }
    }
    if (waiting && !t.card) v.say(LABEL.card);
    t.card = waiting;
    if (talking || v.active) setPhase("speaking");
    else if (waiting) setPhase("card");
    else if (over) {
      if (t.chars === 0 && !t.quiet) {
        t.quiet = true;
        v.say(tr("Je n'ai pas de réponse à lire : regardez l'écran."));
      } else void listen();
    } else setPhase("thinking");
  }, [items, running, waiting, talking, listen]);

  // Un envoi qui n'ouvre aucun tour (serveur occupé, connexion perdue) ne laisse pas la personne attendre.
  useEffect(() => {
    if (phase !== "thinking") return;
    const id = setTimeout(() => {
      if (turn.current && !turn.current.ran) void listen();
    }, 20_000);
    return () => clearTimeout(id);
  }, [phase, listen]);

  const touch = () => {
    if (phase === "hearing") return mic.current?.finish();
    if (phase !== "speaking" && phase !== "thinking") return;
    voice.current?.hush();
    setTalking(false);
    if (running) interrupt();
    void listen();
  };
  const act = phase === "hearing" ? tr("Envoyer maintenant") : phase === "speaking" || phase === "thinking" ? tr("Couper et parler") : LABEL[phase];
  return (
    <section className="voice-chat" aria-label={tr("Conversation vocale")}>
      <button ref={orb} type="button" className={`voice-orb ${phase}`} aria-label={act} title={act} onClick={touch}>
        <Icon name={phase === "speaking" ? "speaker" : phase === "card" ? "shield" : "mic"} size={26} />
      </button>
      <span className="label-row">
        <span role="status">{LABEL[phase]}</span>
        <Info about={tr("Conversation vocale")}>{tr("Parlez : votre phrase part après un court silence. La réponse est lue à voix haute, puis Neo vous écoute de nouveau. Touchez le cercle pour couper la parole. Le code et les tableaux ne sont pas lus. Une autorisation se donne à l'écran, jamais à la voix.")}</Info>
      </span>
      <button type="button" className="btn" onClick={onClose}><Icon name="close" size={14} /> {tr("Quitter")}</button>
    </section>
  );
}
