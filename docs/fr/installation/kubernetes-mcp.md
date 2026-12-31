# Kubernetes : serveurs MCP stdio

[Options de Kubernetes](kubernetes-options.md).

Les serveurs MCP **HTTP** (`url:` dans `mcp_servers`) marchent sans rien de plus : le serveur les appelle lui-même. Un serveur **stdio** est un programme local que le démon MCP (`neo-toolrunner --mcp`) lance et surveille. `mcp.enabled: true` ajoute ce démon au pod, **avec ou sans** les outils :

1. mettez `mcp: {enabled: true}` dans `values.yaml`, autorisez les pods privilégiés dans l'espace de noms, et appliquez (`helm upgrade neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml`) ;
2. déclarez vos serveurs dans `mcp_servers:` de `config.yaml` (et, si le premier démarrage est passé, le bloc `mcp: {enabled: true, socket: /run/neo-mcp/mcp.sock, allow_launchers: true}`) ;
3. les secrets d'un serveur s'écrivent `${NOM}` et se fournissent comme les clés des modèles : une clé `NOM` dans le Secret `neo-llm`.

```
 conteneur neo (uid 10001)                       conteneur mcp (uid 10003, sans aucune capacité)
 résout ${NOM}, demande les démarrages    ───▶     neo-toolrunner --mcp : un sous-cgroup par serveur
                                  /run/neo-mcp/mcp.sock                  les serveurs MCP (stdio)
 initContainer net-guard (NET_ADMIN, une fois) : règles pare-feu du pod visant l'uid 10003
```

Le démon MCP est un conteneur **distinct** de celui des outils, sous un autre uid : sa mémoire contient les secrets de chaque
serveur démarré, et les commandes de l'agent ne doivent pas pouvoir la lire.

Ses garanties sont celles du VPS, reconstruites
comme pour les outils (vérification de l'uid du pair sur la socket, cgroup délégué puis abandon des capacités), plus une
chose que l'unité systemd faisait par `IPAddressDeny=` : **le garde réseau**.

Les serveurs MCP ont besoin d'Internet (leurs
API), mais partagent le réseau du pod avec le serveur, qui croit l'identité que le proxy voisin lui transmet : sans garde, un
serveur MCP pourrait joindre `127.0.0.1:9119` et se faire passer pour n'importe quel utilisateur, ou atteindre l'API du
cluster, les autres services et les métadonnées du fournisseur.

L'initContainer `net-guard` pose donc, une fois, des
règles `iptables` sur l'uid 10003 : refus du loopback, de `0.0.0.0`, des réseaux privés (10/8, 172.16/12, 192.168/16, CGNAT,
lien local dont `169.254.169.254`) et de leurs équivalents IPv6 ; Internet et les résolveurs DNS du pod restent ouverts.
Si les règles ne peuvent pas être posées (noyau sans `iptables`, `NET_ADMIN` refusé), **le pod reste en `Init`** :
jamais de serveur MCP sans garde.

Ce n'est pas un filtrage de sortie par destination : pour n'admettre que certains hôtes,
ajoutez une `NetworkPolicy` d'egress.

**Les commandes des serveurs.** L'image embarque `node`, `npm`, `npx`, `uv`, `uvx` et `python3` (versions : arguments de
construction `NODE_VERSION` et `UV_VERSION`), et le chart lance le démon avec `--allow-launchers` : un serveur se déclare
tel quel, par exemple `command: npx` + `args: ["-y", "@modelcontextprotocol/server-everything"]`, ou `command: uvx` +
`args: ["mcp-server-fetch"]`.

Chaque serveur n'écrit que dans son propre dossier, comme sur un VPS :
[isolation entre serveurs](../administration/mcp-servers.md#8-isolation-entre-serveurs), par le noyau du nœud.

Ajoutez `allow_launchers: true` au bloc `mcp:` de `config.yaml` (le serveur applique aussi la
règle). Ces lanceurs téléchargent le paquet à chaque démarrage du pod (caches dans un `emptyDir` de 512 Mi) : le démon n'a
donc besoin que d'un accès sortant au registre, et un serveur dont vous voulez figer la version s'écrit `paquet@1.2.3`.

Un serveur qui a besoin d'autre chose (Go, Java...) demande une image dérivée (`FROM` la vôtre).

**Mêmes exigences que les outils** : espace de noms `privileged` (posé par vous), nœuds en cgroup v2 ; en plus, un
noyau qui fournit `iptables` (nf_tables ou legacy) et le droit `NET_ADMIN` pour l'initContainer.

**Contrôler** :
`kubectl -n neo logs deploy/neo -c mcp` ne doit pas dire « no MCP server can start (mcp_cgroup_failed) » ;
`-c net-guard` (initContainer, `--previous` n'est pas nécessaire) affiche les deux lignes « net-guard: … ».

**Essayé
sur K3s** : le démarrage du démon, et la garde (depuis l'uid 10003, le serveur, le proxy, les services du cluster, son API et
les métadonnées du fournisseur sont refusés). **Pas essayé** : l'exécution d'un serveur stdio, faute de cgroup v2 sur ce
nœud.
