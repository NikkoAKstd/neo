# Réseau privé, avec seulement Teams public

Pour une entreprise qui héberge neo sur Azure, AWS ou Google Cloud et veut l'interface, la base et les modèles sur son réseau privé. Microsoft Teams appelle tout de même neo depuis Internet, et aucun lien privé ne couvre cet appel : le chart Helm peut publier cette seule adresse sur un second Ingress.

> **Ce qui a été essayé.** Le rendu du chart est testé (`scripts/test-helm-chart.sh`) : l'Ingress public ne porte que les chemins ci-dessous. Rien n'a été essayé sur un vrai réseau Azure, AWS ou Google Cloud, ni avec un vrai locataire Teams. Les recettes viennent de la documentation des fournisseurs.

Partez de [Kubernetes et SSO](kubernetes-sso.md) ; cette page n'ajoute que ce que le réseau privé change.

## Tous les flux

| Flux | Chemin |
|---|---|
| Personnes → interface, terminal | privé : VPN, ExpressRoute / Direct Connect / Interconnect, équilibreur interne |
| Teams → neo | **public**, un seul chemin (`/api/chat/teams`), derrière un WAF ou une passerelle |
| Programmes → [webhooks entrants](../webhooks.md) | public seulement s'ils sont hors du réseau (`publicIngress.hooks`) |
| neo → Teams et Entra ID | sortant, par un pare-feu avec une liste d'hôtes (ci-dessous) |
| neo → modèles, PostgreSQL, coffre, registre de conteneurs | point de terminaison privé (Private Endpoint, PrivateLink, Private Service Connect) et DNS privé |

Hôtes sortants pour Teams : `login.microsoftonline.com`, `login.botframework.com`, `smba.trafficmanager.net`, et `*.sharepoint.com` pour les fichiers. L'émetteur de votre fournisseur d'identité doit aussi être joignable.

## Les deux Ingress

Installez un contrôleur d'entrée interne pour l'interface et gardez-en un public pour le bot (deux `IngressClass`, par exemple `nginx-internal` et `nginx`) :

```yaml
variant: ingress
ingress:
  host: neo.corp.example.com        # DNS privé
  className: nginx-internal
publicIngress:
  enabled: true
  host: bot.example.com             # DNS public, son propre certificat
  className: nginx
  # hooks: true                     # seulement si les appelants des webhooks entrants sont dehors
```

- Le nom public porte `POST /api/chat/teams` (et `/api/hooks/` avec `hooks: true`), rien d'autre : `/`, `/oauth2/` et `/api/ws` y répondent 404.
- Le chart ajoute ces chemins à `OAUTH2_PROXY_SKIP_AUTH_ROUTES` : ils prouvent leur droit à neo, qui vérifie la signature de chaque appel et note les refus dans le journal d'audit. Les routes déjà ouvertes restent.
- Les deux noms doivent différer, sinon le chart refuse de se rendre.

**Dans neo** (Réglages → Intégrations → Slack et Teams → Teams), l'adresse publique est la privée, `https://neo.corp.example.com` : elle sert aux liens que neo écrit dans les messages. **Dans Azure**, donnez au bot comme *messaging endpoint* `https://bot.example.com/api/chat/teams`, et non l'adresse que montre l'écran.

## Filtrage et inondation

Les annotations par défaut du chart limitent les requêtes par adresse source (`limit-rps`). Mettez un WAF ou une passerelle devant le nom public si votre entreprise l'exige. Restreindre aux plages d'adresses de Microsoft n'est **pas** officiellement pris en charge par Microsoft pour les bots, et les pages se contredisent : si vous l'essayez, c'est une barrière de plus, jamais une preuve de qui appelle. neo vérifie de toute façon le jeton de chaque appel.

## Une recette sur Azure

1. **Réseau** : un VNet avec un sous-réseau pour AKS et un pour les points de terminaison privés ; on y accède par VPN ou ExpressRoute.
2. **AKS** : cluster privé si le serveur d'API ne doit pas être public. Deux contrôleurs d'entrée : un avec `service.beta.kubernetes.io/azure-load-balancer-internal: "true"`, un public.
3. **Azure OpenAI** : un point de terminaison privé et la zone DNS privée `privatelink.openai.azure.com` ; désactivez l'accès réseau public. Déclarez-le comme [fournisseur compatible OpenAI](../config/models.md).
4. **Azure Database for PostgreSQL** : un point de terminaison privé (ou l'intégration VNet) ; voir [haute disponibilité](../high-availability.md).
5. **Registre et secrets** : Container Registry et Key Vault avec des points de terminaison privés.
6. **Sortant** : Azure Firewall avec les hôtes ci-dessus.
7. **Nom public** : Application Gateway avec WAF devant le contrôleur public si voulu. Application Gateway ne valide pas le jeton de Microsoft ; API Management le peut, neo le fait dans tous les cas.

| Besoin | AWS | Google Cloud |
|---|---|---|
| Cluster | EKS | GKE |
| Équilibreur interne | `service.beta.kubernetes.io/aws-load-balancer-scheme: internal` | `networking.gke.io/load-balancer-type: "Internal"` |
| Modèles | Bedrock, par PrivateLink | Vertex AI, par Private Service Connect |
| PostgreSQL | RDS en sous-réseaux privés | Cloud SQL avec IP privée |
| Filtrage sortant | Network Firewall | Cloud NGFW |
| WAF | AWS WAF | Cloud Armor |

## Sans aucune ouverture entrante : Slack

Slack n'a besoin d'aucune adresse publique : neo se connecte à Slack ([Socket Mode](../chat.md)). Un déploiement qui n'utilise que Slack laisse `publicIngress` éteint et n'a besoin que d'une sortie vers Slack.
