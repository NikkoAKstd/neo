# Banc d'essai SSO local (OAuth2/OIDC avec un IdP gratuit)

Teste de bout en bout la connexion de la WebUI : navigateur → `oauth2-proxy` (:4180) → IdP → retour avec
`X-Forwarded-Email` → `neo-server` (loopback :9119). Même mécanisme que la variante `ingress` du chart (`deploy/helm/neo`)
(voir [docs/installation/kubernetes-options.md](../../docs/installation/kubernetes-options.md)), mais en local.

## 1. Compte IdP gratuit (Auth0, plan Free)
1. Créez un tenant sur auth0.com, puis *Applications → Create Application → Regular Web Application*.
2. *Allowed Callback URLs* : `http://localhost:4180/oauth2/callback` ; *Allowed Logout URLs* : `http://localhost:4180`.
3. Créez un utilisateur (*User Management → Users*) avec un e-mail de test, puis **ouvrez sa fiche et passez
   l'e-mail à « vérifié »** (ou cliquez le lien de vérification reçu) : un utilisateur créé au tableau de bord a
   `email_verified: false`, et `oauth2-proxy` refuse alors la connexion (« email in id_token isn't verified »).
4. Notez Domain (issuer = `https://<domain>/`, **avec** la barre finale), Client ID, Client Secret.

(Alternatives gratuites : Okta Developer, Google Cloud OAuth, Keycloak en Docker : mêmes variables, voir la doc.)

## 2. Lancer
```bash
cp sso.env.example sso.env      # remplir issuer, client id/secret, cookie secret (le secret du client va ICI, jamais ailleurs)
$EDITOR config.yaml             # auth.allowed_logins : l'e-mail de l'utilisateur de test, AVANT le premier lancement
cargo build -p neo-server
./run.sh                        # oauth2-proxy local (brew install oauth2-proxy) ou Docker (Linux, --network host)
```
`run.sh` ne copie `config.yaml` dans `.home/` qu'au **premier** lancement : si vous le modifiez ensuite, éditez
`.home/config.yaml` (ou supprimez `.home/`) puis relancez. `sso.env` et `.home/` sont ignorés par git.

Ouvrez http://localhost:4180 : redirection vers l'IdP, connexion, retour sur la WebUI.

## 3. Ce qu'il faut vérifier
| Cas | Attendu |
|---|---|
| Utilisateur dans `allowed_logins` | WebUI accessible |
| Utilisateur authentifié mais absent de `allowed_logins` | connexion à l'IdP réussie, mais le serveur répond 403 `{"detail":"forbidden"}` (même corps quelle que soit la cause : le serveur ne journalise pas le motif) |
| `curl -i -XPOST http://127.0.0.1:9119/auth/web/session -H 'X-Neo-Web: 1' -H 'x-forwarded-email: <e-mail listé>'` | **200 avec un jeton** : tout processus local qui joint le loopback peut forger l'en-tête (limite connue, voir `crates/server/src/auth/identity.rs`). Avec un e-mail non listé, sans l'en-tête ou sans `X-Neo-Web` : 403. Seul un pair **non loopback** est rejeté (cas couvert par `auth_sso.rs`, pas testable avec curl ici) |
| `http://localhost:4180/oauth2/sign_out` | cookie du proxy supprimé, redirection. **Auth0 garde sa propre session** : le retour sur `http://localhost:4180` vous reconnecte sans mot de passe. Pour une vraie déconnexion : `http://localhost:4180/oauth2/sign_out?rd=https%3A%2F%2F<domain>%2Fv2%2Flogout%3Fclient_id%3D<client id>%26returnTo%3Dhttp%3A%2F%2Flocalhost%3A4180` avec `OAUTH2_PROXY_WHITELIST_DOMAINS=<domain>` dans `sso.env` et `http://localhost:4180` dans *Allowed Logout URLs* |

Les cas du serveur sans IdP sont déjà couverts par `cargo test -p neo-server --test auth_sso`.

## 4. Diagnostic
- **Le proxy s'arrête au démarrage** (`oidc: issuer did not match` / erreur de découverte) : il lit
  `<issuer>/.well-known/openid-configuration` au lancement. L'issuer doit être **identique** à celui du jeton : pour Auth0,
  `https://<domain>/` avec la barre finale ; vérifiez avec `curl <issuer>.well-known/openid-configuration`. Avec un domaine
  personnalisé, utilisez ce domaine.
- **Page IdP « Callback URL mismatch »** : *Allowed Callback URLs* doit valoir exactement
  `http://localhost:4180/oauth2/callback` (même schéma, hôte `localhost` et non `127.0.0.1`, même port).
- **Erreur du proxy après la connexion** (« email in id_token isn't verified », « neither the id_token nor the profile
  URL set an email ») : e-mail non vérifié (voir 1.3) ou absent des revendications (le scope `openid email profile` est déjà le défaut d'oauth2-proxy).
- **403 de neo-server** : regardez l'e-mail réellement transmis, `http://localhost:4180/oauth2/userinfo` (une fois
  connecté), puis comparez-le à `auth.allowed_logins` de `.home/config.yaml` (casse ignorée, pas d'espaces).
- **Boucle de redirections / cookie** : `OAUTH2_PROXY_COOKIE_SECURE=false` est nécessaire en HTTP ; effacez les cookies
  de `localhost`.
