# Serveur distant : `neo --server`

[La CLI](../cli.md).

![CLI : neo --server](../../assets/screenshots/cli/remote.png)

```bash
neo --server https://neo.<tailnet>.ts.net          # converser
neo --server neo.<tailnet>.ts.net -c               # reprendre la dernière conversation, commencée au téléphone ou sur le web
git diff | neo --server neo.<tailnet>.ts.net -q -  # une question, une réponse
```

La conversation, le modèle, les outils et la mémoire restent **sur le serveur** ; ici, on ne fait que taper et lire. Ni configuration, ni clé, ni base sur cette machine. L'invite porte le nom du serveur, pour ne pas se tromper d'endroit : c'est là que l'agent agit.

- **Connexion par Tailscale** : rien à faire, comme pour l'app et le web ; votre compte doit être dans `auth.allowed_logins`. Aucun mot de passe, et rien n'est gardé sur le disque. `https` obligatoire (`http` seulement vers cette machine).
- **Connexion par le SSO de l'entreprise** (Okta, Entra ID, Keycloak…) : la première commande ouvre votre navigateur sur la page de connexion, puis continue dans le terminal. Les suivantes ne demandent rien pendant 12 heures, même dans un script : un jeton d'accès, sans moyen de le renouveler, est gardé dans `sign-ins/` du dossier de données, lisible par vous seul. `neo logout <adresse>` l'efface. L'administrateur doit avoir [ouvert le terminal](../installation/kubernetes-sso.md#ouvrir-le-terminal--neo---server) ; sinon la CLI le dit.
- **SSO sans navigateur ici** (machine jointe en SSH) : la CLI affiche l'adresse à ouvrir ailleurs. La page finale ne se charge pas, c'est normal : copiez son adresse dans le terminal.
- **Depuis ici** : `@fichier`, les images et `!commande` lisent **cette** machine et envoient le résultat au serveur. C'est la façon de lui montrer un fichier local.
- **Approbations, questions, plans** : posés dans ce terminal ; si vous répondez d'abord sur le téléphone, la carte se retire. Sans terminal (`-q` dans un script), un autre écran connecté peut répondre ; sinon l'appel est refusé.
- **Coupure** : un tour continue sans vous. La CLI se reconnecte (deux minutes d'essais environ) et affiche ce qui manque ; sinon elle donne la commande de reprise.
- **Options** : `-q`, `-m`, `-p`, `-r`, `-c`, `--cwd`, `--plan`, `--yolo`, `-Q`, `--show-reasoning`, `--output-format`. Refusées : `--max-*`, `--json-schema`, `--input-format`, `--retry`.
- **Commandes** : `/new`, `/sessions`, `/resume`, `/fork`, `/title`, `/history`, `/undo`, `/plan`, `/yolo`, `/model`, `/effort <niveau|auto>`, `/compact`, `/usage`, `/status`, `/skills`, vos commandes personnalisées du serveur et celles des skills. Les autres (`/diff`, `/code`, `/doctor`…) sont sur la page web du serveur ou dans la CLI de la machine qui l'héberge.
