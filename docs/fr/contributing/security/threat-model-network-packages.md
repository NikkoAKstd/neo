# Modèle de menace : réseau des commandes et installation de paquets

Date : 2026-11-19. Complète `threat-model-tools.md` (T1, T4, résiduel « réseau des outils »), `threat-model-web-code-cron.md` (SSRF de `web_fetch`, `execute_code`) et `threat-model-approvals.md` (cartes, plancher). Comportement aligné sur hermes-agent, défaut prudent.

## 1. État des lieux avant ces politiques (lecture du code et des unités)

### 1.1 Ce que `shell_exec` et `execute_code` peuvent faire côté réseau
Les deux lancent un sous-processus du démon (`neo-toolrunner`, uid `neo-tools`) dans un sous-cgroup d'appel (`crates/tools/src/daemon/shell.rs`, `code.rs`). Ils héritent de l'espace de noms réseau de l'hôte (aucun `unshare`) ; seules les règles de l'unité `deploy/neo-tools.service` s'appliquent, à tout le cgroup :

| Question | Réponse (code et unité) |
|---|---|
| Familles d'adresses | `RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6` : IPv4 et IPv6 permis ; `AF_NETLINK`, `AF_PACKET`, `AF_VSOCK`... refusés (pas de socket brut). |
| Accès Internet | **Ouvert** : `IPAddressAllow=any` est volontairement absent (une entrée Allow l'emporterait sur Deny) ; tout ce qui n'est pas dans `IPAddressDeny=` est accordé. DNS : les stubs `127.0.0.53/32` et `127.0.0.54/32` de systemd-resolved sont admis (`IPAddressAllow=`). |
| Loopback / `localhost` du serveur | **Refusé** : `127.0.0.0/8` et `::1/128` sont dans `IPAddressDeny=` (le port 9119 du serveur est injoignable ; les formes détournées `0.0.0.0`, `127.1`, `::ffff:127.0.0.1` retombent sur la loopback et sont filtrées au niveau paquet : critère 2). Seuls les deux stubs DNS en `/32` y échappent. |
| API de métadonnées cloud | **Refusée** : `169.254.0.0/16` (dont `169.254.169.254`) et `fe80::/10`. |
| Réseau local / tailnet | **Refusés** : `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `fc00::/7`, `100.64.0.0/10` (CGNAT et Tailscale), `fd7a:115c:a1e0::/48`. |
| Non couvert par l'unité | multicast, `255.255.255.255`, `192.0.0.0/24`, `198.18.0.0/15`, `240.0.0.0/4` et les plages de documentation : joignables en théorie (rien à y joindre en pratique sur un VPS) ; **sockets Unix abstraits de l'hôte** (même espace de noms réseau) et sockets Unix de fichier lisibles par tous ; **DNS comme canal** (tout nom est résolu par le résolveur admis : exfiltration par noms possible) ; tunnels sortants vers un hôte public (`ssh -R`, `nc`, `socat`, `curl` vers Internet : rien ne les distingue d'un `curl` ordinaire). |
| Politique par appel | Aucune : tout ou rien selon l'unité. |

### 1.2 Ce que `web_fetch` interdit (SSRF)
`crates/tools/src/daemon/web/{ssrf,fetch}.rs`, dans le démon (pas un sous-processus) : GET seulement, `http`/`https`, ports 80 et 443 seulement, pas d'identifiants dans l'URL, hôte = nom DNS simple ou adresse IP déjà canonique (les écritures décimale `2130706433`, hexadécimale `0x7f.1`, octale `0177.0.0.1`, `127.1` sont refusées comme forme), 2048 octets au plus ; le nom est résolu une fois par le démon et CHAQUE adresse est jugée puis la connexion est ÉPINGLÉE à l'adresse jugée ; redirections suivies à la main (5 au plus), chaque saut rejugé ; adresses refusées : non spécifiée, loopback, privées, lien-local (métadonnées), CGNAT, multicast et diffusion, réservées (`192.0.0.0/24`, documentation, `198.18.0.0/15`, `240.0.0.0/4`), IPv6 mappée / compatible / NAT64 / 6to4 jugée sur l'IPv4 enveloppée, ULA, lien-local et site-local, Teredo, documentation. **C'est la même logique que réutilise le proxy** (`check_addr`).

Écarts trouvés en lisant les tests d'upstream et corrigés depuis (`web_fetch` en profite) : adresses IPv4-translated `::ffff:0:a.b.c.d` (RFC 2765), `2001:2::/48` (benchmarking), `2001:20::/28` (ORCHIDv2) refusées ; tout caractère de contrôle dans l'URL (tabulation, retour à la ligne : le parseur WHATWG les supprime en silence) est un refus.

## 2. Décisions (prudentes, à confirmer)
- `tools.network` : `open` (DÉFAUT), `allowlist`, `deny`. **Recommandation : `allowlist` (registres de paquets) ou `deny`** dès que l'agent traite des contenus non fiables ; `open` laisse l'exfiltration par DNS ou par un hôte public.
- `tools.packages` : `deny` (DÉFAUT : toute installation est refusée sans carte) ou `approve` (une carte à chaque installation). Installation système : toujours refusée (plancher).
- Les deux clés sont dans `tools.*` : AU PLANCHER de l'outil `config` (l'agent ne peut ni les lire pour les changer, ni les modifier, ni par sous-arbre, casse ou valeur JSON en chaîne : `crates/store/tests/config_network.rs`).
- Imposition CÔTÉ DÉMON : le démon a son propre PLAFOND (`/etc/neo/tools-network`, root, non inscriptible par d'autres ; absent = `open`, invalide = `deny`). La politique effective d'un appel est la plus stricte du plafond et de la demande du serveur (`NetSettings::meet`). Le serveur n'envoie que `tools.network` ; l'argument `net` du modèle est toujours remplacé (`ProxyTool::prepare_args`).
- `github.com` n'est PAS un registre par défaut (dépendances git = code arbitraire) : à déclarer explicitement. Préréglages : `@pypi` (`pypi.org`, `files.pythonhosted.org`), `@npm` (`registry.npmjs.org`), `@crates` (`crates.io`, `index.crates.io`, `static.crates.io`), `@registries` (les trois).
- `cli_run` (commandes à identifiants déclarées par un humain, `tools.credentials`) n'est PAS sous `tools.network` : elles ont besoin de leur API (`gh`) et restent sous les seules règles IP de l'unité.

## 3. Mécanismes

### 3.1 `deny` : espace de noms réseau vide par appel
Entre `fork` et `exec`, l'enfant fait `unshare(CLONE_NEWUSER | CLONE_NEWNET)` (`crates/tools/src/daemon/netns.rs`). Sans root ni capacité, seul un espace de noms utilisateur permet de créer un espace de noms réseau : c'est le mécanisme réaliste ici (pas de nftables, pas de root). Effet vérifié par test réel (`netns_isolation.rs`) : `/proc/net/dev` ne liste que `lo` (éteinte), aucune route ; ni Internet, ni le loopback du serveur, ni le réseau local, ni les métadonnées, ni IPv6 ; sockets Unix abstraits de l'hôte inaccessibles ; capacités nulles après `exec` (l'uid n'a pas de correspondance dans le nouvel espace de noms utilisateur : l'enfant ne peut ni rallumer une interface ni rejoindre l'espace de noms de l'hôte).

**Coût** : l'unité doit autoriser `RestrictNamespaces=user net` (drop-in `network.conf`, écrit par `install.sh --tools-network`, et `isolation.conf`, voir plus bas). Les commandes de l'agent peuvent alors créer leurs propres espaces de noms utilisateur : surface noyau des espaces de noms non privilégiés (une classe de vulnérabilités du noyau). Alternative sans cette surface : `network-offline.conf.example` (`PrivateNetwork=yes` pour le démon ENTIER, fait par systemd, `web_fetch` compris) ; ou rester en `open`.

**Autorisé par défaut depuis l'installateur** (`isolation.conf`, `--tools-namespaces allow`), même quand `tools.network` est `open` : le mode Code et le panneau Git lancent leur git local en `deny`, sur des dépôts dont le contenu n'est pas de confiance, et ne marcheraient pas sinon. Ce que l'on perd : en `open`, l'unité interdisait tout espace de noms aux commandes de l'agent ; elle permet désormais `user` et `net` (ni `mnt`, ni `pid`, ni les autres). Restent en place : aucune capacité (`CapabilityBoundingSet=` vide), `NoNewPrivileges`, les règles IP de l'unité, qui suivent le cgroup et non l'espace de noms. Refus : `--tools-namespaces deny`, conservé aux mises à jour ; le serveur le voit avant tout téléchargement (`CodeMode::check`) et ne retombe jamais sur un git avec réseau.

**Échec fermé** : si le noyau ou l'unité refuse `unshare` (`RestrictNamespaces=yes`, `user.max_user_namespaces=0`, `kernel.unprivileged_userns_clone=0`), `spawn` échoue et l'appel est REFUSÉ avec un message qui nomme la cause (« network isolation the policy requires ») ; la commande n'est jamais lancée sans isolement.

### 3.2 `allowlist` : espace de noms vide + proxy filtrant du démon
Même espace de noms vide, plus : l'enfant allume `lo`, crée un socket d'écoute sur `127.0.0.53:3128` DANS son espace de noms et l'envoie au démon par `SCM_RIGHTS` ; le démon accepte les connexions des commandes et les sert depuis SON espace de noms (`netproxy.rs`). `127.0.0.53` est l'adresse de loopback que l'unité admet déjà (`IPAddressAllow=127.0.0.53/32`) : le filtre IP de l'unité ne coupe donc pas ce lien (et `127.0.0.1`, lui, resterait coupé). Les variables `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` (et minuscules), `NO_PROXY=` sont injectées : pip, npm, cargo, curl, git les lisent.

**Garantie forte (contrairement à un simple proxy par variables d'environnement)** : le proxy est le SEUL passage ; du code qui ignore les variables n'atteint rien, l'espace de noms étant vide. La limite « du code malveillant peut ignorer le proxy » n'existe donc QUE si l'isolement est refusé, auquel cas l'appel ne tourne pas.

Pour chaque demande (`CONNECT hôte:port`, ou `GET http://hôte/...` en HTTP clair, qui est réécrit : `Host` imposé, `Connection: close`, en-têtes de proxy retirés) :
1. l'hôte doit être un nom DNS exact de la liste, avec son port (443 par défaut) ; refus de toute adresse IP écrite (décimale, hexadécimale, octale, `127.1`, IPv6, `[::1]`, `::ffff:`, zone `%eth0`), de tout nom interne (`localhost`, `*.localhost`, `metadata.google.internal`, `*.internal`, `*.local`, nom sans point), de toute syntaxe ambiguë (`@`, `\`, espace, `%`) ; aucun joker, aucun sous-domaine implicite ;
2. le démon résout le nom, puis CHAQUE adresse de la réponse doit passer `check_addr` : une seule adresse interne (loopback, privée, lien-local, métadonnées, CGNAT, mappée IPv6, ULA...) refuse tout (**protection contre le DNS rebinding : jugé APRÈS la résolution, sur les adresses réellement utilisées**) ; DNS en échec ou sans réponse = refus ;
3. la connexion va à l'adresse jugée (pas de seconde résolution) ;
4. le proxy ne suit jamais de redirection : le client la suit, et la nouvelle demande repasse par le même jugement (une redirection vers `http://169.254.169.254/` est refusée) ;
5. bornes : en-tête de 16 Kio lu en 10 s, 32 connexions, 10 min par connexion ; les refus sont des 403 à texte fixe (rien de la demande n'est renvoyé), journalisés par hôte et port seulement.

### 3.2 bis Services internes (`tools.network.internal`)
Seule exception à « aucune adresse privée » : un service déclaré par nom exact, port et plage (`nexus.corp.internal:443 10.20.0.5/32`), en `allowlist` seulement, à la fois dans le fichier du démon et dans `config.yaml` (le démon ne retient que l'intersection, `daemon/net.rs::effective`). La plage est forcément dans RFC 1918 ou ULA, /16 (IPv6 : /48) au plus large : loopback, lien-local (métadonnées), CGNAT (tailnet), `fd00:ec2::254` n'y entrent pas. À chaque demande, le proxy exige que TOUTES les adresses résolues soient dans la plage et qu'aucune ne soit une interface de la machine (`netproxy.rs::check_internal`) ; les noms internes (`.internal`, `.lan`, sans point) ne sont admis que par ce chemin. Le navigateur, `web_fetch` et les serveurs MCP n'en profitent pas. L'unité du démon reçoit `IPAddressAllow=<plage>` : la plage entière est alors ouverte à l'unité, d'où l'intérêt d'un /32 ; les commandes, dans leur espace de noms vide, ne passent toujours que par le proxy. Résiduel : un service ouvert est une voie de sortie vers ce service pour un agent qui a lu un contenu piégé ; les approbations existantes ne changent pas.

### 3.3 Installation de paquets
- Reconnaissance (`crates/core/src/approval/packages.rs`), sur les commandes LUES (guillemets retirés, `sudo`/`env`/`sh -c`/sous-shells pelés) :
  - **système** (`apt`, `dnf`, `yum`, `rpm`, `dpkg -i`, `zypper`, `apk`, `pacman -S`, `brew`, `snap`... ; `pip --user`, `--break-system-packages`, `--target/--prefix/--root` hors de l'espace ; `npm -g`, `yarn global`, `--prefix` hors espace ; `cargo install --root` hors espace ; `conda`) : REFUSÉE par le plancher, `yolo`, mode `off` et `cron_mode: approve` n'y changent rien ;
  - **locale** (`pip install`, `python -m pip`, `uv`, `pipx`, `poetry`, `npm install/i/ci/add`, `pnpm`, `yarn`, `bun`, `npx`, `cargo add/install/fetch`, `go install/get`, `gem`, `bundle`, `composer`) : `deny` la refuse ; `approve` pose une carte À CHAQUE FOIS (ni `yolo`, ni `off`, ni `smart`, ni liste blanche `approvals.allow`, ni « toujours » mémorisé, ni `tools.allow.always` ne la sautent ; la carte n'offre que `once`/`deny`) ; refusée dans un run sans humain (cron, Kanban) quel que soit `cron_mode` ;
  - **script distant** (`curl | sh`, `bash <(curl ...)`, « télécharger puis exécuter », règles de `detect`) : avec `approve`, carte à chaque fois ; avec `deny` (défaut) la décision historique est inchangée (carte selon le mode).
- Confinement de l'effet : la reconnaissance ne remplace pas le confinement, elle le double. L'uid `neo-tools` ne peut écrire que dans `/var/lib/neo-tools` (`ProtectSystem=strict`, image de taille fixe) et les `tmpfs` ; `HOME` est le dossier de la session, donc `~/.cache/pip`, `~/.npm`, `~/.cargo` y sont ; une installation globale échoue d'elle-même (critère 30). **Le quota de l'espace de travail ne compte pas les écritures du shell** (T4) : une installation volumineuse n'est bornée que par la taille de l'image de `/var/lib/neo-tools` (partagée entre sessions) et par `TemporaryFileSystem`, pas par le quota par session ; installer dans un venv (`python3 -m venv .venv`, non traité comme une installation) place les paquets dans la session.
- Hôtes : avec `allowlist`, seuls les hôtes déclarés sont joignables ; la validation de la config exige qu'un registre connu y figure quand `tools.packages: approve`. Avec `open`, les registres sont joignables comme tout Internet (recommandation : `allowlist`). Avec `deny`, `approve` est refusé à la validation (rien à installer).
- Non couvert, dit sans détour : un nom de programme construit par une expansion (`$P install x`), `python -c "import pip; ..."`, un script déjà écrit qui installe, `make install` d'un projet : la carte de la commande est la seule barrière, et le réseau (`allowlist`) borne d'où le code peut venir. La vérification de paquets malveillants par OSV (`osv_check.py` d'upstream) n'est pas portée : elle exigerait un accès à `api.osv.dev` depuis le serveur ; l'approbation humaine de chaque installation et la liste d'hôtes en tiennent lieu.

### 3.4 Verrous anti-contournement
| Contournement | Réponse |
|---|---|
| Ignorer `HTTP_PROXY`, connexion directe | `allowlist`/`deny` : espace de noms vide, rien à joindre (tests `netns_isolation.rs`, critères 26 à 28). `open` : non couvert, c'est le mode historique. |
| Tunnels (`ssh -L/-R`, `nc`, `socat`, `curl` interne) | `allowlist`/`deny` : sans socket réseau hors proxy ; le proxy ne parle que HTTP `CONNECT`/`GET` vers un hôte NOMMÉ de la liste (un `CONNECT` vers un port SSH d'un hôte listé n'est possible que si le port est listé). `open` : un tunnel vers un hôte public est indistinguable d'un autre trafic ; les adresses internes restent refusées par l'unité. |
| DNS exotique (DoH, DoT, noms-charges) | `allowlist`/`deny` : aucun résolveur dans l'espace de noms ; le démon ne résout QUE les hôtes de la liste, après les avoir comparés par nom (un nom hors liste n'est jamais résolu : pas de canal par noms). `open` : DNS ouvert (canal de fuite, accepté, voir §6). |
| IPv6 | Même filtre d'adresses (mappée, NAT64, 6to4, translated, ULA, lien-local, Teredo...) ; l'espace de noms n'a aucune interface IPv6. |
| Redirections HTTP vers une adresse privée | rejugées à chaque saut par le proxy ; `web_fetch` : déjà (5 sauts). |
| Écritures `[::ffff:127.0.0.1]`, `2130706433`, `0x7f.1`, `127.1`, `localhost`, `foo.localhost` | refusées à la validation de la config et à chaque `CONNECT` (table de `netpolicy_upstream.rs`). |
| Le modèle forge `net` | remplacé par le serveur ; le démon prend de toute façon le plus strict de son plafond. |
| Un serveur compromis demande `open` | le plafond du démon l'emporte (critère 29). |
| Sockets Unix abstraits / fichiers de l'hôte | `allowlist`/`deny` : abstraits isolés par l'espace de noms ; sockets de fichier : inchangé (`InaccessiblePaths=` de l'unité). |

## 4. Matrice des garanties par mode
| | `open` (défaut) | `allowlist` | `deny` |
|---|---|---|---|
| Internet | ouvert (hors plages de l'unité) | hôtes de la liste seulement, par le proxy | aucun |
| Loopback du serveur, LAN, métadonnées | refusés par l'unité (BPF) | injoignables (espace de noms vide) ET refusés par le proxy | injoignables |
| Rebinding DNS | sans objet pour un `curl` direct (l'unité filtre par adresse) | jugé après résolution | sans objet |
| Contournement par le code | possible vers un hôte public | impossible (si l'isolement est refusé : l'appel ne tourne pas) | impossible |
| Exige | rien | `RestrictNamespaces=user net`, noyau avec espaces de noms utilisateur | idem (ou `PrivateNetwork=yes`) |

## 5. Exigences et tests
Tests : `crates/core/tests/{netpolicy,approval_packages}.rs`, `crates/tools/tests/{netproxy,netns_isolation,netpolicy_upstream,net_policy}.rs`, `crates/store/tests/config_network.rs`, `crates/server/tests/packages_policy.rs`, `crates/tools/tests/shell_limits.rs` (trois cas privilégiés `#[ignore]`, bout en bout de `shell_exec` avec cgroup délégué).

## 6. Critères d'acceptation sur la machine cible (`scripts/verify-isolation.sh 26 27 28 29 30`)
| # | Critère |
|---|---|
| 26 | `deny` : `/proc/net/dev` ne liste que `lo` ; ni Internet, ni métadonnées, ni loopback, ni IPv6 ne répondent. Si le démon REFUSE l'isolement : échec fermé vérifié (rien lancé) et signalé. |
| 27 | `allowlist` : `HTTPS_PROXY=http://127.0.0.53:3128`, connexion directe impossible, hôte hors liste refusé, hôte de la liste joignable (sauf `NEO_VERIFY_OFFLINE=1`). |
| 28 | 14 cibles internes refusées par le proxy (loopback du serveur, `localhost`, métadonnées, `metadata.google.internal`, réseaux privés, CGNAT, `[::1]`, `[::ffff:127.0.0.1]`, décimal, hexadécimal, octal, `127.1`) et `GET http://169.254.169.254/` refusé. |
| 29 | plafond `/etc/neo/tools-network` (root, non inscriptible par d'autres) : une demande `open` du serveur ne l'assouplit pas (sauté sans plafond). |
| 30 | écritures et installations hors de l'espace refusées par le système (`/usr/local`, `/etc`, `/opt`, `apt-get`, `pip --target /usr/...`, `npm -g`, `sudo`) ; l'espace de la session reste inscriptible. |

## 7. Résiduel accepté
1. **`open` reste le défaut** : exfiltration par DNS ou par un hôte public, tunnels sortants, sockets Unix abstraits de l'hôte, plages non couvertes par l'unité. Recommandation : `allowlist`.
2. `RestrictNamespaces=user net` est posé par défaut (mode Code, `allowlist`, `deny`) : surface noyau des espaces de noms utilisateur non privilégiés accordée aux commandes de l'agent (même uid que le démon). `--tools-namespaces deny` la retire, avec le mode Code. `network-offline.conf.example` évite cette surface au prix de `web_fetch`.
3. Un hôte de la liste est de confiance entière : `pypi.org` peut servir du code ; `github.com` (si ajouté) permet de pousser des données vers un dépôt public. Le proxy ne lit pas le TLS : aucun filtrage de chemin, de méthode ni de volume.
4. Le proxy sert tous les appels d'un même démon sans quota de débit (32 connexions par appel, 10 min) ; l'espace disque des installations n'est borné que par l'image (§3.3).
5. `cli_run` n'est pas sous `tools.network` (§2).
6. Le jugement d'installation lit des commandes : il se contourne par un script écrit puis lancé (la carte est alors la seule barrière).
7. IPv4 et IPv6 du démon : les règles IP de l'unité sont par adresse ; les plages non listées en §1.1 restent ouvertes en `open`.
8. Pas d'OSV (§3.3).

## 8. Non vérifié sans systemd, VPS ou root
- Ici (banc de développement, root, noyau avec espaces de noms utilisateur, cgroup v1) : vérifiés pour de vrai l'espace de noms vide, la perte des capacités, le passage du socket d'écoute et le proxy (`netns_isolation.rs`), la logique du proxy avec résolveur simulé, la politique, la config, les cartes.
- NON vérifiés ici : l'interaction avec `IPAddressDeny=` / `IPAddressAllow=` (que `127.0.0.53` traverse bien le filtre BPF de l'unité entre l'espace de noms de l'appel et le démon), `RestrictNamespaces=user net` dans l'unité réelle, le comportement sous l'uid `neo-tools` (ici : root), `shell_exec`/`execute_code` de bout en bout avec cgroup v2 délégué (trois tests `#[ignore]` dans `shell_limits.rs`), le DNS réel du démon, `install.sh --tools-network` en vrai (seul le plan `--dry-run` est testé), les critères 26 à 30. À faire sur le VPS avant d'activer `allowlist` ou `deny`.
