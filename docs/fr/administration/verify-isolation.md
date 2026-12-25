# Vérifier l'isolation

`scripts/verify-isolation.sh` éprouve l'isolation des outils **sur votre machine**, par le même chemin que l'agent. Lancez-le après l'installation, après chaque mise à jour, et après tout changement de dossier, de réseau ou de serveur MCP.

## Lancer

Le script est dans l'archive de la version. Pour l'obtenir dans `~/neo` :

```bash
curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | bash -s -- --download-only
cd ~/neo
sudo scripts/verify-isolation.sh            # les 33 critères
sudo scripts/verify-isolation.sh 2 14       # seulement ceux-là
```

**neo est arrêté pendant les contrôles**, puis relancé, même après un échec ou Ctrl-C. Prévoyez une courte coupure.

Le script ne lit jamais votre `.env`, votre base ni votre configuration. Il crée ses propres fichiers témoins et les retire.

## Lire le résultat

| Ligne | Sens |
|---|---|
| `OK` | le contrôle a eu lieu et il est bon |
| `ÉCHEC` | l'isolation ne tient pas sur ce point ; le script s'arrête. Corrigez, puis relancez |
| `SAUT` | le contrôle n'a **pas** pu se faire (pas d'Internet, aucun dossier déclaré…). Ce n'est pas une réussite |

Un passage complet finit par « Les 33 critère(s) demandés sont vérifiés. ».

## Les critères

| N° | Ce qui est vérifié | Page |
|---|---|---|
| 1 à 9 | Les outils ne lisent ni la base, ni les clés, ni la configuration ; ne joignent ni le serveur ni le tailnet ; ne modifient pas les programmes ; respectent leurs plafonds. Seul le serveur peut parler au démon | [Outils isolés](isolated-tools.md) |
| 10 à 12 | `web_fetch` refuse les adresses internes, y compris après une redirection, et les requêtes douteuses | [Outils isolés](isolated-tools.md) |
| 13 et 15 | `execute_code` : appels sensibles soumis au serveur, 50 appels au plus, boucle infinie arrêtée, script calme non tué | [Outils isolés](isolated-tools.md) |
| 14 | Commandes et Python ne joignent ni réseau privé, ni lien local, ni tailnet | [DNS des outils](isolated-tools.md#3-dns-des-outils) |
| 16 à 21 | Le démon MCP : comptes séparés, réseau, secrets, mémoire, nombre de serveurs | [Serveurs MCP](mcp-servers.md) |
| 22 à 25 | Les dossiers de l'hôte : rien par défaut, lecture seule respectée, sorties du dossier et fichiers sensibles refusés | [Dossiers de l'hôte](host-folders.md) |
| 26 à 30 | Le réseau des commandes : `deny`, `allowlist`, adresses internes, plafond, installation hors de l'espace | [Réseau et paquets](network-and-packages.md) |
| 31 à 33 | Les processus d'arrière-plan : visibles de leur seule conversation, arrêtés avec elle et avec le serveur | [Modèle de menace](../contributing/security/threat-model-processes.md) |

Les critères 23 à 25 sont sautés tant qu'aucun dossier n'est déclaré ; le critère 22 l'est dès qu'il y en a un. Un passage sans aucun `SAUT` n'est donc pas possible en une fois : c'est normal.

## Réglages utiles

À placer avant la commande : `sudo VERIFY_NAME=example.org scripts/verify-isolation.sh`.

| Variable | Rôle |
|---|---|
| `VERIFY_NAME`, `VERIFY_URL` | nom et page publics servant de témoins (`example.com`, `https://example.com`) |
| `VERIFY_PRIVATE_NAME` | un nom qui se résout en adresse privée, pour tester ce refus (ex. `10.0.0.1.nip.io`) |
| `NEO_VERIFY_OFFLINE=1` | machine sans Internet : les témoins publics deviennent des `SAUT` |
| `VERIFY_STOP_SERVER=0` | n'arrête pas neo ; des critères échouent si le serveur occupe les démons |

## Ce que le script ne couvre pas

Les cartes d'approbation, les sous-agents et la file des tâches planifiées relèvent du serveur : des tests automatisés les couvrent ([contribuer](../../../CONTRIBUTING.fr.md)). Faites aussi l'essai à la main dans l'interface : demandez une écriture, refusez-la une fois (rien ne doit être écrit), puis acceptez.
