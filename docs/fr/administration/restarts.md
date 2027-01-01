# Redémarrer et mettre à jour sans couper les gens

## Un redémarrage planifié

**Réglages › Système › Redémarrer le serveur** (administrateurs) ne coupe pas ce qui est en train d'être répondu :

1. neo attend les réponses en cours, au plus `server.restart_wait_s` (300 s). Une réponse qui n'attend qu'une personne (une approbation, une question) ne retient pas le redémarrage : elle est arrêtée et peut être reprise ensuite, **sa carte n'est pas conservée**.
2. Pendant ce temps, les messages écrits dans neo sont **gardés puis traités après le redémarrage, une fois** ; les tâches planifiées et Kanban ne partent pas (celles manquées s'exécutent ensuite) ; dans Slack et Teams, neo demande de renvoyer le message.
3. L'écran dit combien de réponses et de personnes il attend, avec **Redémarrer maintenant** pour les urgences et **Annuler**.

Tout le monde voit un bandeau pendant que neo attend. Sous le même bouton, un **message à tout le monde** (texte simple, une semaine au plus) annonce une panne du fournisseur ou un arrêt prévu ; il est écrit dans le journal d'audit. Les réglages qui attendent un redémarrage sont tous appliqués par ce seul redémarrage.

```bash
curl -X POST   …/api/server/restart -d '{"wait_s": 600}'   # ou {"now": true}
curl -X DELETE …/api/server/restart                        # annuler
```

## Un arrêt demandé par le système

Sur `SIGTERM` (`systemctl restart`, un déploiement Kubernetes), neo attend de la même façon, au plus `server.stop_wait_s` (20 s), puis s'arrête ; un second signal arrête tout de suite. L'attente, plus environ 60 s pour fermer, doit tenir dans le délai que laisse le système :

- **systemd** : 90 s par défaut. Pour attendre plus, réglez `server.stop_wait_s` et, avec `systemctl edit neo`, `TimeoutStopSec=` au-dessus, plus 60.
- **Kubernetes** (le chart Helm laisse 60 s) : gardez `stop_wait_s` à 20 ou moins, sauf si vous montez `terminationGracePeriodSeconds`.

Avec deux serveurs sur PostgreSQL, l'autre prend le relais dès que le premier a fini.

## Des mises à jour dans une fenêtre de maintenance

```yaml
update:
  check: true
  auto_install: true
  window: sun 03:00        # UTC ; ou `03:00` tous les jours
```

Avec une fenêtre, neo installe dans l'heure qui la suit, après la même attente, au lieu d'attendre que personne ne soit connecté (ce qui peut ne jamais arriver dans une équipe).
