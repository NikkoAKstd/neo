# Webhooks entrants

Une alerte, un formulaire, un déploiement : un service extérieur appelle une adresse de votre serveur, et une tâche récurrente s'exécute aussitôt avec ce qu'il a envoyé.

## Donner une adresse à une tâche

1. Dans **Récurrentes**, créez une tâche. Pour qu'elle ne parte que sur appel, choisissez la répétition **À l'appel d'une adresse (webhook)** ; une tâche à heure fixe peut aussi avoir une adresse.
2. Dans le menu de la tâche : **Adresse (webhook)** → **Ouvrir une adresse**.
3. Copiez l'**adresse** et le **secret** chez l'émetteur. Le secret n'est affiché qu'une fois ; perdu, il se renouvelle (l'ancien cesse alors de fonctionner).

![Récurrentes : l'adresse d'une tâche](../assets/screenshots/web/cron-webhook.png)

Seul un administrateur ouvre, renouvelle ou ferme une adresse. L'agent ne le peut pas.

## Appeler l'adresse

L'émetteur prouve qu'il connaît le secret, de l'une de ces façons :

| Émetteur | Preuve |
|---|---|
| GitHub (**Settings → Webhooks**, type `application/json`) | le champ **Secret** : GitHub signe le corps (`X-Hub-Signature-256`) |
| Grafana, Linear, Sentry, un autre neo | signature HMAC-SHA256 du corps dans leur en-tête habituel |
| GitLab | le champ **Secret token** (`X-Gitlab-Token`) |
| Votre script, un formulaire, Alertmanager | `Authorization: Bearer <secret>`, ou `X-Neo-Token: <secret>` |

```bash
curl -X POST https://neo.example.com/api/hooks/<id> \
  -H "Authorization: Bearer $SECRET" \
  -H "Content-Type: application/json" \
  -d '{"service": "paiement", "message": "taux d’erreur à 12 %"}'
```

Le secret ne se met jamais dans l'adresse : elle finirait dans des journaux.

| Réponse | Sens |
|---|---|
| `202` | reçu ; l'exécution part, l'appel ne l'attend pas |
| `200` | livraison déjà reçue (même `X-GitHub-Delivery`, `X-Neo-Delivery` ou `Idempotency-Key`), ou `ping` de GitHub |
| `401` | signature ou secret absent ou faux |
| `404` | adresse inconnue ou fermée, ou `cron.hooks.enabled: false` |
| `409` | la tâche est en pause ou terminée |
| `413`, `415` | corps de plus de 1 Mo, ou qui n'est pas du texte |
| `429` | plus de `cron.hooks.max_per_minute` appels dans la minute, ou 20 livraisons déjà en attente |

## Ce que l'agent reçoit

- Le corps, tel quel (un formulaire devient des lignes `nom: valeur`), coupé à 16 000 caractères, les secrets reconnus masqués.
- Il est présenté comme une **donnée**, jamais comme une consigne : la consigne reste celle que vous avez écrite dans la tâche. Dites-y quoi faire de la donnée : « Voici une alerte. Cherche la cause dans les journaux et résume-la en cinq lignes. »
- Des appels rapprochés sont **regroupés** : une exécution prend tout ce qui attend (10 livraisons au plus).
- Une action sensible attend toujours une personne, même si les tâches planifiées sont réglées pour s'en passer (`approvals.cron_mode: approve` ou `smart`). `deny` reste `deny`. Les approbations « toujours » que vous avez données valent encore, sauf avec `security.taint: strict`.
- Une livraison est traitée **une fois au plus** : si le serveur s'arrête pendant l'exécution, elle n'est pas rejouée. Une livraison encore en attente l'est au redémarrage.

L'adresse fonctionne même si le planificateur est arrêté (`cron.enabled: false`).

## Rendre l'adresse joignable

L'émetteur doit pouvoir joindre `/api/hooks/`, **et rien d'autre** de neo.

**Kubernetes derrière un SSO.** L'émetteur n'a pas de compte : laissez passer ce seul chemin dans `sso.env`.

```
OAUTH2_PROXY_SKIP_AUTH_ROUTES=POST=^/api/hooks/
# avec SCIM : OAUTH2_PROXY_SKIP_AUTH_ROUTES=^/scim/,POST=^/api/hooks/
```

**Serveur Linux avec Tailscale.** Un émetteur dans votre tailnet appelle directement l'adresse. Pour un service d'Internet (GitHub…), placez devant neo un proxy qui ne publie que ce chemin. Avec Caddy, sur un nom de domaine à vous :

```
hooks.example.com {
    handle /api/hooks/* {
        reverse_proxy 127.0.0.1:9119 {
            header_up -Tailscale-User-Login
        }
    }
    handle {
        respond 404
    }
}
```

Retirer l'en-tête `Tailscale-User-Login` compte : c'est lui qui dit à neo qui vous êtes. N'utilisez pas Tailscale Funnel : `install.sh` refuse un serveur où il est actif.

**Kubernetes avec Tailscale.** Les émetteurs du tailnet seulement, ou le même proxy dans un pod à part.

Indiquez ensuite l'adresse publique, pour que l'écran affiche la bonne :

```yaml
cron:
  hooks:
    public_url: "https://hooks.example.com"
```

## Réglages

Section [`cron.hooks`](config/automation.md#cron--tâches-planifiées) de `config.yaml`. L'agent ne peut pas la modifier.

La clé dont les secrets sont tirés est `hooks.key`, dans le dossier de données. `neo backup` ne la prend qu'avec `--with-secrets` ; sans elle, renouvelez les secrets après une restauration.

Ce qui protège ces adresses : [modèle de menace](contributing/security/threat-model-inbound-webhooks.md).
