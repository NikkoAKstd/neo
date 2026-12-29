# Voice conversation

[All the pages about the interface](../web.md).

When the input is empty, the send button becomes **Voice conversation** (sound bars). Press it: you speak, your sentence is sent after a short silence, the answer is read aloud as it is written, then neo listens to you again.

![Voice conversation, on a phone](../assets/screenshots/web/voice-mobile-en.png)

- **Interrupting**: touch the circle; the answer stops and neo listens to you. While you speak, touching it sends right away.
- **An approval is given on the screen**, never by voice. neo says it is waiting, and the card is above the circle.
- Code, tables and addresses are not read. A long answer stops after about a minute and a half: the rest is on the screen.
- The microphone closes when you leave, or after three minutes without a word. The screen stays on during the conversation.

**What you need**: a microphone and a page in HTTPS (or `localhost`), and a transcription model in [`routing.voice`](../config.md). The voice is that of the `routing.speech` model; without it, your browser's.

**Where the sound goes**: speech is detected in the browser. Only the sentences spoken leave, to your server, which sends them to the transcription model; nothing is kept.

**Cloned voices** (Settings → Models, Voice card): record your voice or drop a file (3 minutes at most), check the consent, then ask the agent for an audio file "with my voice". It needs an OpenRouter provider with its key; the excerpt stays in `<data_dir>/voices/` and goes to OpenRouter at each generation. A voice is only visible to the person who created it.

![Settings: cloned voices](../assets/screenshots/web/settings-voices-en.png)
