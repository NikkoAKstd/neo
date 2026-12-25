# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users
Une personne technique qui fait tourner Neo sur sa machine ou son serveur, seule ou pour une équipe, et s'en sert tous les jours : sessions longues, plusieurs agents (profils), plusieurs projets rattachés à des dossiers de l'hôte. Poste de travail d'abord ; le téléphone sert à suivre un tour et à approuver, pas à tout faire.

## Product Purpose
`neo` est une réécriture en Rust de hermes-agent : un agent conversationnel avec outils (fichiers, shell, web, MCP), mémoire, skills, tâches planifiées et salons multi-profils. La WebUI (`web/`, Next.js en export statique, servie par `neo-server`) est le poste de pilotage dans le navigateur : conduire des conversations, regrouper les sessions en projets, parcourir les fichiers d'une conversation, régler modèles, skills et profils. Elle réussit quand on y passe une journée sans ouvrir le terminal.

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
1. L'état est toujours lisible : profil, workspace, modèle et mode d'approbation visibles sans être bruyants.
2. Densité d'outil professionnel : peu de décoration, hiérarchie nette, actions au bon endroit.
3. Le clavier et les sessions longues d'abord : rien ne saute, le flux de lecture n'est jamais interrompu.
4. Les actions à risque sont explicites ; les états vides, d'erreur et de chargement sont conçus, pas laissés au hasard.
5. Bureau d'abord, mobile fiable pour suivre et approuver.

## Accessibility & Inclusion
Cible : WCAG AA (contraste, focus visible, navigation clavier, `prefers-reduced-motion`, thème clair et sombre).
