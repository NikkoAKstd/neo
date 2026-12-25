// Les voix clonées : l'enregistrement (ou le fichier) est converti en WAV mono dans le navigateur, seul
// format que tous les modèles de clonage acceptent, puis confié au serveur.

import { apiJson } from "./api";

export type Voice = { id: string; name: string; model: string; created_at: number };
export type VoiceList = { available: boolean; models: string[]; voices: Voice[] };

export const MAX_SECONDS = 180;
const RATE = 24000;

/** Un WAV PCM 16 bits mono : la moyenne des canaux, coupée à [`MAX_SECONDS`]. */
export function wavBytes(channels: Float32Array[], rate: number): Uint8Array {
  const n = Math.min(channels[0]?.length ?? 0, MAX_SECONDS * rate);
  const out = new Uint8Array(44 + n * 2);
  const v = new DataView(out.buffer);
  const tag = (at: number, s: string) => [...s].forEach((c, i) => v.setUint8(at + i, c.charCodeAt(0)));
  tag(0, "RIFF");
  v.setUint32(4, 36 + n * 2, true);
  tag(8, "WAVE");
  tag(12, "fmt ");
  v.setUint32(16, 16, true);
  v.setUint16(20, 1, true);
  v.setUint16(22, 1, true);
  v.setUint32(24, rate, true);
  v.setUint32(28, rate * 2, true);
  v.setUint16(32, 2, true);
  v.setUint16(34, 16, true);
  tag(36, "data");
  v.setUint32(40, n * 2, true);
  for (let i = 0; i < n; i++) {
    const s = Math.max(-1, Math.min(1, channels.reduce((a, c) => a + (c[i] ?? 0), 0) / channels.length));
    v.setInt16(44 + i * 2, Math.round(s < 0 ? s * 32768 : s * 32767), true);
  }
  return out;
}

/** N'importe quel son que le navigateur sait lire, en WAV (`data:`). */
export async function toWavDataUrl(sound: Blob): Promise<string> {
  const ctx = new AudioContext({ sampleRate: RATE });
  try {
    const audio = await ctx.decodeAudioData(await sound.arrayBuffer());
    const wav = wavBytes(Array.from({ length: audio.numberOfChannels }, (_, i) => audio.getChannelData(i)), audio.sampleRate);
    let bin = "";
    for (let i = 0; i < wav.length; i += 0x8000) bin += String.fromCharCode(...wav.subarray(i, i + 0x8000));
    return `data:audio/wav;base64,${btoa(bin)}`;
  } finally {
    void ctx.close();
  }
}

export const listVoices = () => apiJson<VoiceList>("/api/voices");
export const addVoice = (name: string, model: string, audio: string) =>
  apiJson("/api/voices", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name, model, audio, consent: true }) });
export const deleteVoice = (id: string) => apiJson(`/api/voices/${encodeURIComponent(id)}`, { method: "DELETE" });
export const testVoice = (id: string) => apiJson<{ data_url: string }>(`/api/voices/${encodeURIComponent(id)}/test`, { method: "POST" });
