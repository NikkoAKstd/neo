# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users
Neo est installé par une personne technique, mais utilisé par tout le monde. Deux publics, qui peuvent être la même personne :

- **Qui installe et administre** : fait tourner Neo sur sa machine ou son serveur, choisit les modèles, les agents, les droits et les dossiers de l'hôte. Les réglages peuvent lui parler en termes techniques.
- **Qui s'en sert tous les jours**, technique ou non : pose une question, joint un document, suit une réponse, approuve une action, reprend une conversation. Le Chat et ce qui l'entoure se comprennent sans connaître ni les modèles, ni les outils, ni le serveur.

Poste de travail d'abord (sessions longues, plusieurs agents et projets) ; le téléphone sert à suivre un tour et à approuver, pas à tout faire.

## Product Purpose
`neo` est une réécriture en Rust de hermes-agent : un agent conversationnel avec outils (fichiers, shell, web, MCP), mémoire, skills, tâches planifiées et salons multi-profils. La WebUI (`web/`, Next.js en export statique, servie par `neo-server`) est le poste de pilotage dans le navigateur : conduire des conversations, regrouper les sessions en projets, parcourir les fichiers d'une conversation, régler modèles, skills et profils. Elle réussit quand on y passe une journée sans ouvrir le terminal, et quand une personne non technique obtient son résultat sans demander d'aide à qui l'a installé.

## Positioning
Un agent auto-hébergé dont l'interface montre honnêtement ce qui se passe : quel profil, quel workspace, quel modèle, quels droits (mode d'approbation), quels fichiers. Rien d'envoyé à un tiers, aucun compte chez nous ; l'accès passe par l'identité Tailscale ou le SSO de l'entreprise.

## Operating Context
Modes de la WebUI : Chat, Artefacts (les livrables versionnés de l'agent), Projets, Salons, Tâches (Kanban), Planifié (cron), Mémoire, Fichiers (+ Git), Réglages, CLI (REPL rejoué dans le navigateur). Une session appartient à un projet via son dossier de travail ; un projet peut référencer un workspace partagé ; les profils ont chacun leurs projets et droits. Les actions à risque passent par des cartes d'approbation ; le plancher de sécurité ne se contourne jamais depuis l'UI.

## Capabilities and Constraints
- Export statique Next.js, aucune dépendance serveur Node ; React 18, CSS global (`web/src/app/globals.css`), pas de bibliothèque de composants.
- Protocole : JSON-RPC sur WebSocket (`/api/ws`) + REST ; interface en français et en anglais.
- Le navigateur ne voit jamais un chemin réel d'hôte hors racines déclarées (`tools.roots`).
- Les réglages sensibles (clés, racines, politique globale) ne se modifient pas depuis le navigateur.

## Brand Commitments
**neo**, sur le thème de *Matrix*, en version sobre. Accent vert phosphore, noir teinté de vert ou papier froid, texte neutre ; la pluie de signes reste réservée à l'accueil, au mode Matrix et aux chargements. L'ossature est celle d'un outil (surfaces bordées, boutons en relief, titres gras, tables denses), le ton aussi : aucune citation du film dans l'interface.

## Evidence on Hand
Aucun témoignage. Ne rien inventer de tel. Les captures sont générées sur des données fictives (`scripts/screenshots`).

## Product Principles
1. L'état est toujours lisible : profil, workspace, modèle et mode d'approbation visibles sans être bruyants, et nommés avec des mots que comprend qui n'a rien installé.
2. Densité d'outil professionnel : peu de décoration, hiérarchie nette, actions au bon endroit. La densité porte sur la mise en page, pas sur le jargon : le détail technique reste à un geste (repli, info-bulle, Réglages) plutôt qu'imposé à tout le monde.
3. Le clavier et les sessions longues d'abord : rien ne saute, le flux de lecture n'est jamais interrompu.
4. Les actions à risque sont explicites ; les états vides, d'erreur et de chargement sont conçus, pas laissés au hasard.
5. Bureau d'abord, mobile fiable pour suivre et approuver.
6. Une erreur ou un refus dit quoi faire ensuite, ou à qui le demander.

## Accessibility & Inclusion
Cible : WCAG AA (contraste, focus visible, navigation clavier, `prefers-reduced-motion`, thème clair et sombre).
