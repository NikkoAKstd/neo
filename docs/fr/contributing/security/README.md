# Modèles de menace

Chaque page décrit ce qu'un attaquant peut tenter, ce qui l'arrête, le test qui le prouve et le risque qui reste. L'hypothèse de départ est toujours la même : **une page web, un fichier ou la sortie d'une commande peut piloter l'agent**. Le serveur est de confiance ; les outils et ce qu'ils rapportent ne le sont pas.

| Sujet | Page |
|---|---|
| Fichiers et commandes, démon isolé (menaces T1 à T5, critères 1 à 9) | [outils](threat-model-tools.md) |
| Web, `execute_code`, sous-agents, tâches planifiées (T6 à T12, critères 10 à 15) | [web, code et planification](threat-model-web-code-cron.md) |
| Skills, serveurs MCP, mémoire (T13 à T18, critères 16 à 21) | [skills, MCP et mémoire](threat-model-skills-mcp-memory.md) |
| Dossiers de l'hôte (critères 22 à 25) | [dossiers de l'hôte](threat-model-host-folders.md) |
| Réseau des commandes, paquets (critères 26 à 30) | [réseau et paquets](threat-model-network-packages.md) |
| Processus d'arrière-plan, terminal, garde-fous de fichiers (critères 31 à 33) | [processus](threat-model-processes.md) |
| Cartes d'approbation, `yolo`, plancher | [approbations](threat-model-approvals.md) |
| Droits et modèles par profil | [profils](threat-model-profiles.md), [modèles](threat-model-models.md) |
| Commandes lancées avec un identifiant (`cli_run`) | [commandes à identifiants](threat-model-cli-run.md) |
| Coffre de secrets, masquage, sites, hooks | [secrets et hooks](threat-model-secrets-hooks.md) |
| Interface web | [interface web](threat-model-web.md) |
| Page de connexion par clé d'accès (`docker compose`) | [clés d'accès](threat-model-passkeys.md) |
| `neo --server` derrière un SSO | [terminal et SSO](threat-model-remote-sso.md) |
| Recherche, pages, X, images | [web et médias](threat-model-web-media.md) |
| Suivi des pull requests | [pull requests](threat-model-pull-request.md) |
| Navigateur de l'agent | [navigateur](threat-model-browser.md) |
| Écran de l'agent, ordinateur prêté (`computer`) | [écran](threat-model-computer.md) |
| Client MCP : OAuth, SSE, ressources | [client MCP](threat-model-mcp-client.md) |
| `neo mcp serve` : neo lu par un autre agent | [serveur MCP](threat-model-mcp-server.md) |
| Hub de skills, curateur | [hub de skills](threat-model-skills-hub.md) |
| Plugins : installation, activation | [plugins](threat-model-plugins.md) |
| Webhooks entrants (`/api/hooks/`) | [webhooks entrants](threat-model-inbound-webhooks.md) |
| API pour d'autres programmes (`/v1/`) | [API](threat-model-api.md) |
| Slack et Teams (`chat`) | [Slack et Teams](threat-model-chat.md) |
| Recherche par le sens (`semantic`) | [Recherche par le sens](threat-model-semantic.md) |
| Agenda et e-mails d'Oracle | [agenda et e-mails](threat-model-day.md) |
| Liens de lecture d'une conversation (`/share/`) | [conversation partagée](threat-model-shared-conversation.md) |
| Mémoire externe, délégation en arrière-plan, webhooks | [mémoire externe et webhooks](threat-model-memory-webhooks.md) |
| Harnais externes (Claude Code, Codex…) sous un autre compte | [harnais](threat-model-engine.md) |
| Service qui crée un démon par profil | [provisionnement](threat-model-provisioner.md) |
| Outils dans d'autres pods Kubernetes, un pod par sous-agent | [outils dans d'autres pods](threat-model-tools-pods.md) |
| Comptes, rôles, conversations d'autrui (mode entreprise) | [isolation entre comptes](../tenant-isolation.md) |
| Outils sous root, **pour le développement seulement** | [outils sous root](root-tools.md) |

Les tests qui rejouent ces menaces, une par une : [tests de sécurité](../security-tests.md).

Les critères sont ceux de `scripts/verify-isolation.sh` ; pour les lancer : [vérifier l'isolation](../../administration/verify-isolation.md).

**Une modification qui touche une frontière de sécurité met à jour le modèle concerné**, dans la même pull request. Ce dossier est relu par son propriétaire (`.github/CODEOWNERS`).
