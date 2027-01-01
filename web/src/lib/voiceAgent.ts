// L'agent de la conversation ouverte : le serveur n'envoie la voix qu'à un fournisseur qui peut recevoir ses données.

let agent: string | undefined;

export const setVoiceAgent = (name: string | undefined) => {
  agent = name;
};

/** `/api/audio/<action>`, avec l'agent de la conversation. */
export const audioUrl = (action: "transcribe" | "speak") => `/api/audio/${action}${agent ? `?profile=${encodeURIComponent(agent)}` : ""}`;
