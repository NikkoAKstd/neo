# Sécurité

[English](SECURITY.md) · Français

## Signaler une vulnérabilité

**N'ouvrez pas d'issue publique.** Passez par le formulaire privé de GitHub : l'onglet **Security** du dépôt, puis **Report a vulnerability**.

Indiquez :

- la version (`neo version`) et le mode d'installation ;
- ce qu'un attaquant peut faire, et ce qu'il lui faut au départ (un compte, une page lue par l'agent, un accès à la machine…) ;
- les étapes pour le reproduire, avec des données et des clés fictives.

N'envoyez jamais une vraie clé, un vrai jeton ni une vraie conversation.

## Versions prises en charge

Seule la dernière version publiée reçoit des correctifs. `neo update` l'installe.

## Ce qui est une vulnérabilité

neo lance des commandes choisies par un modèle de langage. Ce modèle peut se tromper, ou être influencé par ce qu'il lit. Les protections ne comptent pas sur sa bonne conduite. Sont donc des vulnérabilités :

- une action qui devait demander votre accord et qui part sans lui ;
- une commande de l'agent qui lit les clés de neo, sa base ou les données d'un autre profil ;
- une personne qui entre sans y être autorisée, ou qui lit la conversation d'une autre ;
- un secret écrit dans un journal, un export ou une conversation partagée.

Une mauvaise réponse de l'agent, ou une action que vous avez approuvée vous-même, n'en est pas une.

## Comment neo se protège

- [Les outils isolés](docs/fr/administration/isolated-tools.md) et [comment les vérifier](docs/fr/administration/verify-isolation.md) sur votre serveur
- [Les modèles de menace](docs/fr/contributing/security/README.md), par sujet : ce qui est protégé, comment, et quels risques sont acceptés
