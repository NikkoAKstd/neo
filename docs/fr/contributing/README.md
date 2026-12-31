# Contribuer : la documentation technique

Pour qui modifie neo, humain ou agent. Pour **utiliser** neo, voir la [documentation d'utilisation](../README.md).

## Par où commencer

1. [`CONTRIBUTING.md`](../../../CONTRIBUTING.fr.md) : cloner, compiler, tester, proposer un changement.
2. [`CLAUDE.md`](../../../CLAUDE.md) : les consignes que suivent les agents (captures d'écran, espace disque, graphe du code).
3. [Architecture](architecture.md) : les composants, leurs frontières, le trajet d'un message.

## Selon ce que vous changez

| Vous changez… | À lire | À mettre à jour |
|---|---|---|
| le code du serveur ou du noyau | [architecture](architecture.md) | les tests du crate |
| une méthode, une route ou un événement | [contrat](contract/README.md), [contrat relevé](contract/tier1.md), [profils](contract/bot-profiles.md) | le contrat |
| les outils, le réseau, les secrets, les droits | le [modèle de menace](security/README.md) du sujet | ce modèle, et `scripts/verify-isolation.sh` si un critère change |
| l'interface web ou la sortie de la CLI | [`DESIGN.md`](../../../DESIGN.md), [`PRODUCT.md`](../../../PRODUCT.md), [web](../web/extending.md#développement-de-linterface) | les [captures d'écran](../../../scripts/screenshots/README.md) |
| une clé de configuration | [`config.md`](../config.md) | la page de sa section, dans `config/`, et [`config.example.yaml`](../../examples/config.example.yaml) |
| la documentation | [conventions](documentation.md) | l'[index](../README.md) si une page est ajoutée |
| un mécanisme qui touche plusieurs crates | [notes de conception](notes/README.md) | la note |
| une décision qui engage la suite | [décisions d'architecture](adr/README.md) | une nouvelle décision |

## Ajouter un texte

- **À l'écran** : écrivez-le en français dans `tr("…")` et ajoutez sa version anglaise dans `web/src/lib/i18n.en.ts` (un test refuse un oubli).
- **Envoyé par le serveur** (journal, erreur, rapport, webhook, log) : écrivez-le en anglais. Pour l'afficher dans la langue de la personne, l'écran le refait à partir de l'événement et de ses valeurs (`feedTitle` dans `web/src/lib/settings.ts`) ou le traduit dans `web/src/lib/serverText.ts`. Un test refuse une phrase en français dans les sources du serveur.
- **Dans Slack ou Teams** : les deux langues à la fois, `t(config, anglais, français)` (`chat.language`).

## Vérifier et publier

- [Vérifications et releases](ci-cd.md) : `scripts/ci-local.sh`, workflows, publication.
- [Essais en conditions réelles](real-conditions.md) : ce que traverse chaque version publiée, et les vérifications à la main.
- [Tests avec Slack, Teams et les programmes de l'API](connector-tests.md) : ce qui est imité, ce qui tourne contre les vrais services, et les comptes de test à préparer.
- [Vérification manuelle de la CLI](cli-checks.md) : ce que les tests ne couvrent pas.
- [Banc de test SSO local](../../../deploy/local-sso/README.md) : essayer la connexion d'entreprise sur son poste.
