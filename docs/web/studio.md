# Studio: editing what the agent produced

[All the pages about the interface](../web.md).

The **Studio** tab of an artifact opens an editor suited to its type. Everything is saved automatically as a "you" version; saves less than 10 minutes apart are merged into one. If the agent writes a version while you are editing, the Studio says so and lets you keep yours or load its own.

| Artifact | Editor | To install? |
|---|---|---|
| Document, text, code | text field with formatting bar and live preview | no |
| Image | crop, rotate, adjust, filters, drawing, shapes, text, size, AI retouch | no |
| Video | split, capture a frame; with ffmpeg: speed, volume, filters, GIF, MP3 | ffmpeg for the rest |
| Diagram (`diagram`) | draw.io | yes |
| Mermaid diagram (`mermaid`) | source and live rendering | yes |
| Excalidraw drawing (`excalidraw`) | Excalidraw | yes |

An administrator installs the editors in one click, in Settings › System › Studio (or `neo studio install …`). They come from the official releases, their hashes are pinned and verified before extraction, then the server serves them itself, in an isolated frame with no way out.

![Studio: a diagram open in draw.io](../assets/screenshots/web/studio-diagram-en.png)

![Studio: a Mermaid diagram, source and live rendering](../assets/screenshots/web/studio-mermaid-en.png)

![Studio: a Markdown document corrected by hand, with the live preview](../assets/screenshots/web/studio-markdown-en.png)

**Images.** The original is never modified: *Save* writes a new file next to it and a new version of the artifact. A filter replaces the previous one, *Undo* / *Redo* go back over each step, *Original* cancels everything.

![Studio on a phone: retouching an image](../assets/screenshots/web/studio-image-mobile-en.png)

**AI retouch** (visible when `routing.image` names a usable model): describe the change ("replace the sky with a sunset"), possibly after **circling** or **painting** the area; only that area is then replaced. It is **paid**: `media.image.max_per_hour` limits the number of retouches per hour for the whole server. The protocol follows `media.image.edit_api` (`images` for OpenAI, `chat` for OpenRouter and Gemini, or `auto`).

![Studio on a phone: AI retouch of an image, area circled with a finger](../assets/screenshots/web/studio-image-ai-mobile-en.png)

**Self-hosted image services** (up to 6, declared by the administrator in `media.studio.services`): remove a background with `rembg s`, enlarge with a Real-ESRGAN server, etc. Each one has `id`, `label`, `url`, `protocol` (`multipart` or `raw`), `field` and `timeout_s`. The address only comes from the configuration, never from the request or the agent.

**Videos.** Settings apply at once to the player, and nothing is computed before *Save*.

- **Without ffmpeg**: only splitting (in real time, not on Safari) and capturing a frame.
- **With ffmpeg**, editing happens **in the browser**, in WebAssembly: splitting without re-encoding or to the exact frame, speed (×0.25 to ×4), volume, filters, height, target size, GIF export and sound extraction in MP3.
- Re-encoding takes several times the length of the clip; beyond 400 MB, the video is not edited in the browser. Files are limited to 200 MB (`media.studio.max_mb`, 1 to 1024).

![Studio on a phone: editing a video](../assets/screenshots/web/studio-video-mobile-en.png)

**Who can edit.** Outside enterprise mode, anyone who sees the artifact (except a reader). In enterprise mode, only the owner and administrators, unless the owner chose **Let everyone edit** in the artifact's menu.
