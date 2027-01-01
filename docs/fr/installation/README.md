# Installer neo : choisir son mode

Il y a six façons d'installer neo. Répondez à deux questions : **où** doit-il tourner, et **qui** doit y accéder ?

| Votre situation | Mode | Page |
|---|---|---|
| J'ai un serveur Linux et je veux mon agent partout, téléphone compris | **Serveur Linux (VPS)**, accès par Tailscale | [vps-linux.md](vps-linux.md) |
| J'ai un serveur et un nom de domaine, rien d'autre | **docker compose**, connexion par clé d'accès | [docker-compose.md](docker-compose.md) |
| J'ai un cluster Kubernetes et mon équipe utilise Tailscale | **Kubernetes + Tailscale** | [kubernetes-tailscale.md](kubernetes-tailscale.md) |
| J'ai un cluster Kubernetes et un annuaire d'entreprise (Okta, Entra ID, Keycloak, Google…) | **Kubernetes + SSO** | [kubernetes-sso.md](kubernetes-sso.md) |
| …et l'interface doit rester sur un réseau privé, Teams devant tout de même l'atteindre | **Réseau privé** | [kubernetes-private.md](kubernetes-private.md) |
| …et aucun secret client ni mot de passe de base ne doit être gardé | **Identité du pod** | [kubernetes-identity.md](kubernetes-identity.md) |
| Je veux tout sur mon poste, outils isolés compris | **Docker Sandboxes** (Mac, Windows, Linux) | [docker-sandboxes.md](docker-sandboxes.md) |
| Je veux neo dans mon terminal ou mon éditeur, sans serveur | **Poste local** (Mac, Linux) | [poste-local.md](local.md) |

Vous hésitez ? Pour essayer en quelques minutes : [poste local](local.md). Pour un usage quotidien : [serveur Linux](vps-linux.md).

## Ce que chaque mode permet

| | Serveur Linux | Kubernetes | docker compose | Docker Sandboxes | Poste local |
|---|---|---|---|---|---|
| Interface web | oui | oui | oui | oui | avec Tailscale sur le poste |
| Terminal (`neo`) | oui | oui, par `kubectl exec` | oui, par `docker compose exec` | oui, par `sbx exec` | oui |
| Outils de l'agent isolés (fichiers, commandes, code) | oui | en option | oui | oui | en option sur Linux, non sur un Mac : dans l'éditeur, ou avec `neo --tools local`, ils tournent sous votre compte |
| Tâches planifiées, Kanban, salons | oui | oui | oui | oui | seulement quand `neo-server` tourne |
| Mise à jour | `neo update` | nouvelle image | nouvelle image | nouveau kit | `neo update`, ou Homebrew sur un Mac |
| Déjà essayé en conditions réelles | oui, [à chaque version](../contributing/real-conditions.md) | la variante SSO : oui, [à chaque version](../contributing/real-conditions.md), sans vrai fournisseur d'identité. La variante Tailscale : pas encore | pas encore avec un domaine public ; le reste, à chaque image | oui : avec `sbx` sur un Mac | sur Mac : oui, [à chaque version](../contributing/real-conditions.md) |

*Outils isolés* : les commandes de l'agent tournent dans un programme séparé, sous un autre utilisateur, sans accès à vos clés ni aux données de neo.

## Ce qu'il faut dans tous les cas

- **Un modèle de langage** : une clé d'API (OpenRouter par défaut, Anthropic, OpenAI ou toute API compatible), ou un modèle local comme Ollama. Voir [`config.md`](../config/providers.md#providers--providers-de-modèles).
- **Une façon de prouver qui vous êtes**, pour l'interface web : Tailscale, l'annuaire de l'entreprise, une clé d'accès (docker compose), ou un mot de passe (Docker Sandboxes, où un utilisateur seul sur son poste peut [le retirer](docker-sandboxes.md#sans-mot-de-passe)). Le serveur n'écoute que sur sa propre machine et refuse toute personne absente de `auth.allowed_logins`.

> L'image Docker seule n'est pas un mode d'installation : le serveur n'écoute que sur l'adresse locale du conteneur, donc `docker run -p` ne le rend pas joignable. Il lui faut un voisin qui vérifie l'identité, ce que fournissent les modes docker compose, Kubernetes et Docker Sandboxes.

## Ce que l'agent sait de son environnement

neo reconnaît tout seul le mode et le dit à l'agent au début de chaque conversation, pour qu'il se comporte en conséquence :

| Mode | Ce que l'agent apprend |
|---|---|
| Serveur Linux, docker compose | il travaille dans un espace isolé du serveur, pas sur votre ordinateur ; pour le serveur lui-même, il vous donne la commande à lancer |
| Kubernetes | ses fichiers sont temporaires, et le réseau est fermé ou limité |
| Docker Sandboxes | le dossier de votre projet est le vrai ; le reste disparaît avec le sandbox |
| Machine locale, dans l'éditeur ou avec `neo --tools local` | rien n'est isolé : il agit sur vos vrais fichiers, sous votre compte |
| Machine locale, dans le terminal, sans outils isolés | il n'a ni fichiers ni commandes : il vous donne celle à lancer |

Il sait aussi s'il travaille pour une personne ou pour une [organisation](../enterprise.md). Une conversation déjà ouverte garde ce qu'on lui a dit au départ.

## Après l'installation

1. [Régler les modèles et les options](../config.md)
2. [Découvrir l'interface web](../web.md) ou [la ligne de commande](../cli.md)
3. [Administrer les outils de l'agent](../administration/README.md) (serveur Linux)
4. Un problème ? [Dépannage](../troubleshooting.md)

Vous veniez de Hermes-rust, l'ancien nom de neo ? Voir [Migration](../migration.md#de-hermes-rust-à-neo-10).
