# Les serveurs MCP dans l'interface

Les ajouter, les autoriser et les limiter, dans *Réglages › MCP*. [Toutes les pages sur l'interface](../web.md).

**En ajouter un.** Depuis le **catalogue** de connecteurs distants connus, classés par catégorie (Gmail, Google Agenda et Drive, Slack, Notion, Linear, Atlassian, Asana, GitHub, Sentry, Supabase, Render, Cloudflare, Context7, Hugging Face, Figma, Intercom, Stripe, PayPal), depuis le **registre officiel**, ou à la main. Un connecteur à jeton référence `${GITHUB_TOKEN}` ou `${RENDER_API_KEY}` : définissez sa valeur parmi les secrets. Le serveur est ensuite testé et, pour un connecteur en OAuth, autorisé depuis la liste.

![Réglages : catalogue de connecteurs MCP](../../assets/screenshots/web/settings-mcp-catalog.png)

![Réglages sur téléphone : le catalogue de connecteurs](../../assets/screenshots/web/settings-mcp-catalog-mobile.png)

**Le registre officiel** ([registry.modelcontextprotocol.io](https://registry.modelcontextprotocol.io)) est publié par des tiers et n'est pas vérifié. On y cherche par mot, avec un filtre « Sans clé requise » / « Jeton requis ». Neo n'en garde que ce qui est sûr :

- seuls les serveurs **distants en https** sont proposés (les paquets npm, PyPI ou Docker lanceraient un programme sur l'hôte) ;
- l'installation **relit l'entrée au registre par son nom** : le navigateur n'envoie jamais l'URL ni les en-têtes ;
- un en-tête secret (`Bearer {cle}`) devient `Bearer ${CLE}`, à définir dans le `.env` du serveur ; une adresse à variables, ou un en-tête qui n'est pas un secret, rend la ligne « non installable ici » avec la raison ;
- l'approbation des outils est activée. Le registre ne dit pas si un serveur sans clé demande OAuth : la case « Ce serveur demande une autorisation (OAuth) » le déclare.

![Réglages : registre officiel des serveurs MCP](../../assets/screenshots/web/settings-mcp-registry.png)

![Réglages : ajout d'un serveur MCP](../../assets/screenshots/web/settings-mcp-add.png)

`NEO_MCP_REGISTRY_URL` remplace l'adresse du registre (miroir interne) ; vide, le registre est désactivé. Sans accès au réseau, l'onglet affiche une erreur et les connecteurs recommandés restent disponibles.

**En autoriser un (OAuth).** Le bouton **Autoriser** ouvre la page du fournisseur dans un onglet ; une fois connecté, il devient **Déconnecter** (jetons révoqués puis effacés). **Annuler** abandonne, **Rouvrir la page d'autorisation** relance l'onglet si le navigateur l'a bloqué.

Il faut l'adresse publique de neo, en https (`mcp.oauth.redirect_base`, sans chemin). Tant qu'elle manque, un cadre **Adresse de retour OAuth** la demande à l'administrateur, l'applique **tout de suite**, et montre l'adresse à déclarer chez le fournisseur (`<adresse>/api/mcp/oauth/callback`). Elle ne vient jamais d'un en-tête ; un flux déjà ouvert garde celle qu'il a envoyée.

![Réglages : un serveur MCP en attente d'autorisation](../../assets/screenshots/web/settings-mcp-oauth.png)

![Réglages : adresse de retour OAuth](../../assets/screenshots/web/settings-mcp-oauth-address.png)

![Réglages sur téléphone : adresse de retour OAuth](../../assets/screenshots/web/settings-mcp-oauth-address-mobile.png)

Gmail et Google Workspace exigent un client créé dans votre propre projet Google Cloud : le volet **Client OAuth**, sous le serveur ([détails](../config/mcp.md#client-oauth-dun-serveur-mcp_serversnomoauth)). On y déclare un client pré-enregistré, ou le flux sans navigateur `client_credentials` : identifiant, **nom** de la variable du secret (jamais le secret, qui va dans `.env`), permissions, accès durable, « Remplir pour Gmail ». Le volet dit si la variable est renseignée.

![Réglages : client OAuth d'un serveur MCP](../../assets/screenshots/web/settings-mcp-oauth-client.png)

**Outils.** Sous chaque serveur, un interrupteur par outil (la liste vient du dernier **Tester**) ; un outil éteint n'est proposé à aucun agent. Chaque agent peut restreindre sa liste, jamais l'élargir : [les trois niveaux](../config/mcp.md#outils-mcp--par-outil-et-par-agent). Dans Réglages → Agents, chaque carte indique le nombre de serveurs MCP et d'outils que l'agent peut utiliser.

![Réglages : outils MCP, un interrupteur par outil](../../assets/screenshots/web/settings-mcp-tools.png)

À côté de chaque outil, son approbation : la règle du serveur, une carte à chaque appel, ou jamais de carte. **Droits effectifs** résume ce que le serveur peut faire et la clé qui en décide : [droits des serveurs et des outils MCP](../administration/mcp-permissions.md).

![Réglages : les droits d'un serveur MCP](../../assets/screenshots/web/settings-mcp-grants.png)

![Réglages : agents avec leurs serveurs et outils MCP](../../assets/screenshots/web/settings-agents-mcp.png)

**Un agent ne voit pas les outils d'un serveur ?** Ils sont figés dans une conversation à sa **création**, à partir du dernier test : les conversations ouvertes avant n'en reçoivent pas. Un serveur activé qui n'en donne aucun le dit en rouge :

- *jamais testé*, *configuration changée depuis le test* ou *serveur en panne* ;
- *outils trop lourds pour le budget* : `mcp.max_schema_bytes_per_session` (24 Ko par défaut, 64 Ko au plus) est partagé par tous les serveurs, servis dans l'ordre alphabétique ; celui qui ne tient plus est écarté en entier.

`mcp.max_live` ne joue pas ici : il limite les connexions ouvertes en même temps, pas les outils proposés.

**Serveurs npm.** **Ajouter un serveur npm** (nom, paquet, version facultative, outils à exclure) lance `npx -y <paquet>@x.y.z` dans le démon MCP, avec une version exacte, une approbation par appel et un bouton **Mettre à jour**. Il faut Node.js 18.14 ou plus sur la machine du démon. Le paquet entre dans `mcp.npm_packages`.

Le serveur officiel de draw.io est dans le catalogue sous deux modes : **Local (npm)**, ou **Distant (https)**, sans installation mais avec vos diagrammes envoyés à `https://mcp.draw.io/mcp`. Ouvrez ensuite une nouvelle conversation.

![Réglages : MCP, catalogue Recommandés : draw.io (mode distant ou local au choix), Excalidraw et Mermaid](../../assets/screenshots/web/settings-mcp-drawio.png)

![Réglages : limites et sécurité MCP](../../assets/screenshots/web/settings-mcp-limits.png)

Les limites et la sécurité des serveurs MCP (délais, quotas, redémarrages, vérification des paquets) se règlent au bas de l'onglet, administrateur seulement.

<details>
<summary>En détail : ce que le démon accepte de lancer, et à qui vous faites confiance</summary>

- **La règle** : le démon et la validation de la configuration acceptent la forme exacte `npx -y <nom npm>@x.y.z`, sans autre drapeau, **sans** `mcp.allow_launchers` ni `--allow-launchers`. La version est strictement numérique : ni `latest`, ni intervalle, ni préversion.
- **Le risque** : le démon ne voit pas `config.yaml` ; c'est le serveur qui n'écrit et ne lance que les paquets de la liste. Un serveur compromis pourrait donc faire lancer un paquet npm de son choix, sous le compte du démon, avec ses limites réseau et mémoire. C'est le prix d'une installation sans accès root.
- **La confiance** : choisir une version, c'est faire confiance à l'éditeur du paquet. Le paquet est épinglé, pas ses dépendances ; l'approbation par appel et le contrôle OSV restent actifs.
- **Où** : le démon télécharge le paquet lui-même, dans son dossier et sous son compte. C'est la seule façon qui marche quand il tourne sous un autre compte (`neo-mcp.service`) ou dans un autre conteneur.
- **Mises à jour** : **Mettre à jour** interroge le registre npm, demande confirmation puis réécrit la version (`GET /api/mcp/servers/drawio/npm-latest`, `POST /api/mcp/servers/drawio/npm-update`, audit `mcp.server.update`, rechargement à chaud).
- **draw.io** (`@drawio/mcp` 1.15.1) donne six outils : `get_drawio_reference`, `search_shapes`, `create_drawio_file`, `list_pages`, `get_page` et `set_page`. Les trois outils `open_drawio_*`, qui ouvrent l'éditeur en ligne, sont exclus (`tools.exclude`).
- **Hors ligne** : `neo studio install drawio-mcp --from <cache npm>` (ou `POST /api/studio/drawio-mcp/install`) installe le paquet dans `<dossier de données>/studio/drawio-mcp/`, pour un démon qui lit ce dossier. Il fait `npm ci --ignore-scripts` d'un `package.json` et d'un `package-lock.json` embarqués (97 paquets, empreintes `integrity` vérifiées), puis déclare `mcp_servers.drawio` (`command` = `node` en chemin absolu) si l'entrée n'existe pas. Le cache et les journaux de npm restent dans ce dossier.
- **Dans le code** : la liste `PACKAGES` de `crates/core/src/mcp_builtin.rs` donne à chaque serveur qui y figure un mode « Local (npm) » dans le catalogue ; elle ne contient que draw.io.

</details>

<details>
<summary>API des serveurs MCP</summary>

- Catalogue : `GET /api/mcp/catalog`, `POST /api/mcp/catalog/install {name, enable?}` (`local: true` pour le mode npm). Mêmes contrôles et même audit qu'un ajout manuel ; seulement des serveurs distants en https. Icônes de [simple-icons](https://simpleicons.org) (CC0).
- Registre : `GET /api/mcp/registry?q=&cursor=&limit=` (pages de 20), `POST /api/mcp/registry/install {name, oauth?, as?}`.
- npm : `POST /api/mcp/npm-install`.
- OAuth : `POST|DELETE /api/mcp/servers/{nom}/auth`, `GET|DELETE /api/mcp/oauth/flows/{id}` (l'écran l'interroge toutes les 1,5 s), `GET|PUT /api/mcp/oauth/settings {redirect_base}` (`null` l'efface ; validée comme dans `config.yaml`, consignée au journal d'audit).

</details>
