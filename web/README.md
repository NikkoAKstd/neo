# web : interface de neo

Next.js (App Router, export statique). Servie par `neo-server` ; deux modes : WebApp (`/`) et CLI (`/cli/`).
Installation, accès depuis le poste, développement et sécurité : [`../docs/web.md`](../docs/web.md).

```bash
npm ci
npm test && npm run typecheck
npm run build        # out/
```

- `src/lib/api.ts` : jeton d'accès (échangé contre l'identité Tailscale, gardé en mémoire).
- `src/lib/gateway.ts` : client JSON-RPC du WebSocket (reconnexion, requêtes serveur).
- `src/lib/conversation.ts` : état d'une conversation (pur, testé) et contrôleur.
- `src/lib/cli.ts` : commandes du mode CLI.
- `src/components/` : `Chat` (WebApp), `Terminal` (mode CLI), cartes, sidebar.
