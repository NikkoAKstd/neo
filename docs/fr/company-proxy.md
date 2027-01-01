# Derrière un proxy d'entreprise

Là où le trafic sortant ne passe que par un proxy HTTP, déclarez-le des deux côtés.

**Le serveur** (modèles, Teams et Slack, notifications web, webhooks, connexion MCP, vérification des mises à jour, lecture de pages et outils HTTP lancés par le serveur), dans `config.yaml` :

```yaml
deployment:
  proxy:
    url: "http://proxy.corp.example:3128"
    credentials_env: PROXY_CREDENTIALS      # facultatif : la variable (.env) qui contient utilisateur:motdepasse
    no_proxy: ["*.corp.example"]
```

Sans ce réglage, rien ne change : les variables `HTTPS_PROXY` et `NO_PROXY` comptent là où elles comptaient déjà.

**Les outils** (`web_fetch`, les commandes et le navigateur de l'agent), dans le fichier du démon, propriété de root :

```bash
sudo ./install.sh update --tools-network allowlist --tools-network-allow @registries \
  --tools-proxy http://proxy.corp.example:3128 \
  --tools-no-proxy '*.corp.example'
```

Pour un proxy qui demande un mot de passe, ajoutez `--tools-proxy-auth-env PROXY_CREDENTIALS` et donnez la variable au démon (`sudo systemctl edit neo-tools`, `Environment=PROXY_CREDENTIALS=utilisateur:motdepasse`). L'agent ne peut pas la lire. Avec le chart Helm : `tools.network.proxy` et `tools.network.noProxy` (pas d'identifiants là).

## Ce qui change, et ce qui ne change pas

- Le filtre d'adresses reste : neo refuse les adresses IP et les noms internes, résout le nom et vérifie son adresse, **puis** le demande au proxy. La machine doit donc toujours résoudre les noms extérieurs.
- Les [services internes](administration/network-and-packages.md#services-internes-registre-serveur-git-ou-api-privés), le loopback, les adresses privées, les noms internes (`.internal`, `.local`, `.lan`, sans point) et les hôtes de `no_proxy` ne passent jamais par le proxy.
- Les commandes de l'agent ne suivent le proxy qu'en mode `allowlist`. En `open`, elles se connectent directement : là où le direct est bloqué, prenez `allowlist`.
- Authentification « basic » seulement (pour NTLM ou Kerberos, un relais local tel que Cntlm). Ni SOCKS ni fichier PAC. PostgreSQL ne passe jamais par le proxy.
- Non couvert : le clone `git` du mode Code et les serveurs MCP locaux suivent leurs propres variables d'environnement ; la connexion permanente de Slack (socket mode) est directe.
- Un proxy qui déchiffre le trafic : ajoutez son autorité de certification au magasin de confiance du système.
- Un refus est dit comme tel (`the company proxy asks for credentials…`), et les identifiants n'apparaissent jamais dans les messages.

Avec un coffre d'entreprise : [les secrets du coffre de l'entreprise](company-vault.md).
