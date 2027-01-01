# Réseau : à quoi neo se connecte, et comment le vérifier

Dans un réseau fermé, chaque connexion sortante doit être ouverte par quelqu'un. `neo doctor` liste les hôtes dont cette installation a besoin, d'après sa configuration, et dit où une connexion s'arrête.

```bash
neo doctor --network            # vérifier
neo doctor --network --export   # la liste seule, sans se connecter (--export json pour un programme)
```

Les administrateurs ont la même vérification dans **Réglages › Système › Docteur › Vérifier le réseau**.

## Ce qui est vérifié

Pour chaque hôte et port, dans cet ordre, en s'arrêtant au premier échec :

| Étape | Échec | Ce qu'il faut corriger |
|---|---|---|
| nom | le nom ne se résout pas | la zone DNS (un point de terminaison privé a besoin de sa zone privée) |
| connexion | aucune connexion vers l'adresse | le pare-feu |
| proxy | le proxy refuse ou ne répond pas | autoriser l'hôte sur le proxy |
| certificat | le TLS échoue | l'autorité de certification de l'entreprise dans le système, ou pas d'inspection pour cet hôte |

Rien n'est envoyé au-delà de la poignée de main TLS (la demande de TLS de PostgreSQL comprise) : aucune clé, aucune requête à un modèle, aucun coût. Chaque étape attend trois secondes au plus. Pour essayer les comptes eux-mêmes, utilisez `neo doctor --live`.

Chaque ligne dit si l'adresse est **privée ou publique** et si le proxy a servi. La vérification part de là où la connexion est faite : le serveur, le démon d'outils (les commandes de l'agent) ou le démon MCP, puisque leurs pare-feux diffèrent. Un démon qui ne tourne pas apparaît comme non vérifié.

## Les hôtes qui doivent rester privés

```yaml
deployment:
  private_hosts:
    - db.corp.example.com
    - "*.openai.azure.com"
```

Pour ceux-là, une adresse publique est un échec : un point de terminaison privé sans sa zone DNS se remarque alors.

## Les hôtes par fonction

Seul ce qui est activé est listé.

| Fonction | Hôtes (port 443 sauf mention) |
|---|---|
| Modèles | l'adresse de chaque provider utilisé par un modèle, et son point d'accès des jetons |
| Microsoft Teams | `login.microsoftonline.com`, `login.botframework.com`, `smba.trafficmanager.net` ; pour les fichiers, `*.sharepoint.com` (non listé : le nom dépend de votre organisation) |
| Slack | `slack.com`, `wss-primary.slack.com`, `files.slack.com` |
| Recherche web | le moteur de `web.search` (`api.tavily.com`, `api.search.brave.com`, `api.exa.ai`, `html.duckduckgo.com` ou votre SearXNG), `api.x.ai` pour la recherche sur X |
| Mises à jour | `api.github.com` ; avec l'installation automatique, `github.com` et `release-assets.githubusercontent.com` |
| Mode code | GitHub ou GitLab (serveur et outils) |
| Hub de skills | `api.github.com`, `raw.githubusercontent.com`, l'index de chaque source |
| Serveurs MCP | leur adresse ; `registry.npmjs.org`, ou `pypi.org` et `files.pythonhosted.org`, pour `npx` et `uvx`, ou vos registres ; `registry.modelcontextprotocol.io` (catalogue), `api.osv.dev` |
| Notifications | `fcm.googleapis.com`, `updates.push.services.mozilla.com`, `web.push.apple.com` |
| PostgreSQL | le serveur de `database.url_env`, et le fournisseur d'identité avec `neo_identity` |
| À la demande | `models.dev` (liste des modèles), `artificialanalysis.ai` (classement, avec sa clé) |

Non listé parce que neo ne peut pas le savoir : ce que l'agent va chercher sur le web, ce qu'une commande de l'agent télécharge au-delà de `tools.network.allow`, et ce qu'un serveur MCP stdio contacte de lui-même. Le proxy de connexion (oauth2-proxy) a sa propre configuration : ouvrez-lui votre fournisseur d'identité.

## Derrière un proxy sortant

Le serveur suit `HTTPS_PROXY` et `NO_PROXY` pour ses appels HTTP, et cette vérification fait de même. PostgreSQL ne passe pas par un proxy HTTP. Toutes les parties de neo n'ont pas été vérifiées derrière un proxy : une ligne qui passe ici montre que le proxy laisse passer l'hôte, pas que la fonction a été essayée.

Là où le trafic sortant ne passe que par un proxy HTTP : [derrière un proxy d'entreprise](company-proxy.md).
