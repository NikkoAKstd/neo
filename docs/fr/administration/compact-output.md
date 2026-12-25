# Sorties de commandes raccourcies

Une série de tests ou une compilation peut écrire des milliers de lignes, alors que l'agent n'a besoin que des échecs. neo lui remet une sortie raccourcie, qui dépense moins de tokens.

Le travail est fait par [rtk](https://github.com/rtk-ai/rtk), livré avec neo (archive, images de conteneur). Il n'y a rien à installer.

## Ce qui est raccourci

| Raccourci | Laissé tel quel |
|---|---|
| tests et compilations (`cargo`, `npm`, `pytest`, `go`, `make`, `mvn`…) | `cat`, `head`, `tail`, `ls`, `find`, `wc` |
| `git status`, `git log`, `git pull` | `git diff`, `git show`, `git add`, `git commit`, `git push` |
| `grep`, `docker`, gestionnaires de paquets, linters | `curl`, `psql`, `kubectl`, `aws` |

Le code de sortie est celui de la commande d'origine. Ce que rtk ne connaît pas, ou ne sait pas suivre (une redirection, `$(…)`), s'exécute comme c'est écrit.

À titre d'exemple, le journal d'un `cargo test` en échec passe de 494 Ko à 21 Ko, les échecs en tête. Pour `make`, seule la fin du journal est gardée : l'agent relit la sortie complète quand l'erreur est venue plus tôt.

Restent entiers : les commandes en arrière-plan, les scripts de `execute_code`, les hooks, les tâches planifiées et le git de neo lui-même.

## Lire la sortie complète

Une sortie raccourcie se termine par une ligne comme `full output: rtk recall c020cd724bf8e0ee`. L'agent lance lui-même cette commande quand il a besoin du reste, sans carte d'approbation : elle ne fait que relire ce que la commande a déjà écrit.

Pour tout avoir d'emblée, demandez à l'agent de faire précéder la commande de `RTK_DISABLED=1`.

Les sorties complètes restent sur le serveur, dans `~/.local/share/rtk` du dossier où tournent les commandes du profil : 50 au plus, pendant deux jours. Comme toute sortie, elles peuvent contenir des secrets.

## Approbation et confidentialité

- La carte d'approbation montre la commande telle que l'agent l'a écrite, et l'approbation vient d'abord.
- La commande raccourcie tourne dans le même cloisonnement que l'originale.
- rtk n'envoie rien : sa télémétrie est coupée. neo ne le télécharge jamais ; sa version et sa somme de contrôle sont fixées à l'empaquetage de neo.

## Désactiver

Dans **Réglages → Configuration → Outils et exécution → Avancé**, coupez **Sorties de commandes raccourcies**, ou dans `config.yaml` :

```yaml
tools:
  shell:
    compact_output: false
```

Redémarrez ensuite le serveur : `sudo systemctl restart neo`.

## Bon à savoir

- Certaines commandes n'affichent rien avant leur fin : rtk lit toute la sortie avant de la résumer. Si une telle commande atteint sa limite de temps, il peut ne rester qu'une partie de sa sortie.
- rtk n'existe que sur les serveurs Linux, où tourne le [démon d'outils](isolated-tools.md). Ailleurs, le réglage est sans effet.
