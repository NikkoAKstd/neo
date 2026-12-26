//! Le masquage central des secrets. Les cas viennent de `tests/agent/test_redact*.py`
//! d'hermes-agent.

use std::time::{Duration, Instant};

use neo_core::redact::{
    redact, redact_json, redact_known, redact_with, MASK, MAX_REDACT_BYTES, MIN_KNOWN_LEN,
};
use serde_json::json;

fn unchanged(text: &str) {
    assert_eq!(redact(text), text, "must stay readable");
}

fn masked(text: &str, secret: &str) {
    let out = redact(text);
    assert!(!out.contains(secret), "{secret:?} leaked in {out:?}");
    assert!(out.contains(MASK), "no mask in {out:?}");
}

const V: &str = "q7Zr4Lm9Xc2Vb5Nw8Kd3Hf6J";

// ------------------------------------------------------------ préfixes de clés connus

#[test]
fn known_key_prefixes_are_fully_masked_alone_and_in_sentences() {
    let keys = [
        "sk-proj-abc123def456ghi789jkl012mno345",
        "sk-ant-api03-Zq8vN3pL6xR2tY9wB4mC7dF0hJ5kM1nP",
        "sk-sp-abc123.def456ghi789jkl012",
        "ctx7sk-abcdefghij0123456789",
        "ghp_Ab3dE5gH7jK9mN1pQ3sT5vX7zB9dF1hJ3kL5",
        "github_pat_11AAAAAAA0abcdefghij_klmnopqrstuvwxyz0123456789",
        "gho_Ab3dE5gH7jK9mN1pQ3sT",
        "ghu_Ab3dE5gH7jK9mN1pQ3sT",
        "ghs_Ab3dE5gH7jK9mN1pQ3sT",
        "ghr_Ab3dE5gH7jK9mN1pQ3sT",
        "xoxb-123456789012-123456789012-AbCdEfGhIjKlMnOpQrStUvWx",
        "xoxp-123456789012-AbCdEfGhIjKl",
        "xapp-1-A0123456789-0123456789-abcdef",
        "AIzaSyA1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q",
        "GOCSPX-AbCdEfGhIjKlMnOpQr",
        "ya29.a0AfH6SMBx1234567890abcdefghijklmnop",
        "AQ.Ab8RN6I7aBcDeFgHiJkLmNoPqRsTuVwXyZ0123456789AbCd",
        "1//0gAbCdEfGhIjKlMnOpQrStUvWxYz012345",
        "pplx-abcdefghij1234567890",
        "AKIAIOSFODNN7EXAMPLE",
        "ASIAIOSFODNN7EXAMPLE",
        "sk_live_abcdefghij1234567890",
        "sk_test_abcdefghij1234567890",
        "rk_live_abcdefghij1234567890",
        "SG.abcdefghij1234.ABCDEFGHIJ5678",
        "hf_AbCdEfGhIjKlMnOpQrStUvWxYz0123456789",
        "r8_AbCdEfGhIjKlMnOpQrStUvWxYz0123",
        "npm_AbCdEfGhIjKlMnOpQrStUvWxYz0123456789",
        "pypi-AgEIcHlwaS5vcmcCJGFiY2RlZmdoaWprbG1ub3A",
        "dop_v1_abcdef0123456789abcdef",
        "tvly-dev-abcdefghij0123456789",
        "tvly-abcdefghij0123456789",
        "exa_abcdefghij0123456789",
        "gsk_abcdefghij0123456789ABCD",
        "syt_abcdefghij0123456789",
        "xai-Ab3dE5gH7jK9mN1pQ3sT5vX7zB9dF1hJ3kL5",
        "ntn_abcdefghij0123456789",
        "fw-Ab3dE5gH7jK9mN1pQ3sT5vX7zB9dF1hJ3kL5",
        "fpk_Ab3dE5gH7jK9mN1pQ3sT5vX7zB9dF1hJ3kL5",
        "glpat-abcdefghij0123456789",
        "gloas-abcdefghij0123456789",
        "gldt-abcdefghij0123456789",
        "glrt-abcdefghij.0123456789",
        "glcbt-abcdefghij0123456789",
        "glptt-abcdefghij0123456789",
        "glsa_abcdefghij0123456789_0a1b2c3d",
        "glc_eyJrIjoiQWJjZGVmZ2hpamtsbW5vcHFyc3R1dnd4eXowMTIz",
        "pk-lf-abcdef01-2345-6789",
        "fc-abcdefghij0123456789",
        "fal_abcdefghij0123456789",
        "tvly-prod-abcdefghij0123456789",
        "am_AbCdEfGhIjKlMnOpQrSt0123",
        "gAAAAABabcdefghijklmnopqrstuvwxyz0123456789",
        "bb_live_abcdefghij0123456789",
    ];
    for k in keys {
        assert_eq!(redact(k), MASK, "{k}");
        let sentence = format!("the key {k} was used, then {k}.");
        let out = redact(&sentence);
        assert!(!out.contains(&k[4..]), "{k} -> {out}");
        assert_eq!(out, format!("the key {MASK} was used, then {MASK}."), "{k}");
        // In JSON and quotes.
        let q = redact(&format!("{{\"v\":\"{k}\"}}"));
        assert!(!q.contains(&k[4..]), "{q}");
    }
}

#[test]
fn prefix_matchers_leave_benign_tokens_alone() {
    for t in [
        "sk-learn",
        "scikit-learn",
        "my-sk-learn-config",
        "backup-sk-learn.txt",
        "task-1234567890abcdef",
        "disk-usage-statistics-report",
        "x-request-id",
        "fc-barcelona-fans",
        "fc-list",
        "hf_transfer",
        "am_example_identifier_123",
        "exa_flop",
        "sk_learn_utils",
        "ghp_short",
        "xoxo-hugs",
        "AKIA-not-a-key",
        "glpat-short",
        "tvly-short",
        "fw-short",
        "https://example.com/sk-learn/docs",
        "gitlab-runner-token-rotation",
        "ya29-not-oauth",
        "pk-lf-x",
    ] {
        unchanged(t);
    }
}

#[test]
fn a_glued_identifier_does_not_hide_or_trigger_a_match() {
    // A prefix inside a longer word is not a token; the real key after a separator still is.
    unchanged("mysk-abcdefghijklmnopqrstuvwxyz0123456789");
    let k = "sk-proj-abc123def456ghi789jkl012mno345";
    assert_eq!(redact(&format!("x_{k}")), format!("x_{k}"));
    assert_eq!(redact(&format!("x-{k}")), format!("x-{MASK}"));
    assert_eq!(redact(&format!("({k})")), format!("({MASK})"));
}

#[test]
fn masking_is_idempotent_and_does_not_eat_its_own_mask() {
    let text = "Authorization: Bearer abcdefghijklmnopqrstuvwxyz012345 key=sk-proj-abc123def456ghi789jkl012mno345 \
         https://user:hunter2xyz@host/x password=hunter2 {\"token\": \"opaqueValue123456789\"}";
    let once = redact(text);
    assert_eq!(redact(&once), once);
    assert!(!once.contains("hunter2"));
    assert!(!once.contains("opaqueValue"));
}

// ------------------------------------------------------------ affectations

#[test]
fn env_assignments_with_secret_names_keep_the_name_and_mask_the_value() {
    for (text, secret) in [
        (
            "export OPENAI_API_KEY=sk-proj-abc123def456ghi789jkl012",
            "abc123def456",
        ),
        ("PASSWORD=hunter2", "hunter2"),
        ("DB_PASSWORD=correcthorse", "correcthorse"),
        ("SECRET_TOKEN=bailu", "bailu"),
        ("id_token=local", "local"),
        ("CUSTOM_TOKEN=opaqueValue123456789", "opaqueValue123456789"),
        ("FAL_KEY=abc123def456ghi789jkl012", "abc123def456"),
        ("MYSQL_PASS=ghi789xyzzy", "ghi789xyzzy"),
        (
            "openai_key=xyzzyplugh1234567890abcd",
            "xyzzyplugh1234567890abcd",
        ),
        ("MYTOKEN=opaqueValue123456789", "opaqueValue123456789"),
        ("dbpassword: hunter2xyz", "hunter2xyz"),
        ("rootpasswd: s3cr3tzz", "s3cr3tzz"),
        ("app.dbpassword=hunter2xyz", "hunter2xyz"),
        ("redact_secrets: Zq8vN3pL6xR2tY9wB4m", "Zq8vN3pL6xR2tY9wB4m"),
        ("client_secret=abcdef", "abcdef"),
        ("my_api_key_value=abcdef123456", "abcdef123456"),
        (
            "AWS_SECRET_ACCESS_KEY=/wJalrXUtnFEMIK7MDENGbPxRfiCYEXAMPLEKEY",
            "wJalrXUtnFEMIK7MDENGbPxRfiCYEXAMPLEKEY",
        ),
        (
            "AWS_SECRET_ACCESS_KEY=/wJalrXUtnFEMIK7MDENG/bPxRfiCYEXAMPLEKEY",
            "bPxRfiCYEXAMPLEKEY",
        ),
        (
            "API_SECRET=$argon2id$v=19$m=65536,t=3,p=4$c29tZXNhbHQ$aGFzaHZhbHVl",
            "aGFzaHZhbHVl",
        ),
        (
            "SESSION_SECRET=/8f3kd9sKd0alsKDJ2mfkeisl3kdMc9dksla",
            "8f3kd9sKd0alsKDJ2mfkeisl3kdMc9dksla",
        ),
        (
            "API_SECRET=~wJalrXUtnFEMIK7MDENGbPxRfiCYEXAMPLEKEY",
            "wJalrXUtnFEMIK7MDENGbPxRfiCYEXAMPLEKEY",
        ),
        (&format!("api_key: \"{V}\""), V),
        (&format!("api_key: '{V}'"), V),
        ("password: \"hunter2\"", "hunter2"),
        (&format!("  5|  secret: \"{V}\""), V),
        // A row of `read_file`, a match and a context line of `search_files`.
        (&format!("5|secret: \"{V}\""), V),
        (&format!("5: secret: \"{V}\""), V),
        (&format!("5: export API_SECRET={V}"), V),
        (&format!("5- API_SECRET={V}"), V),
        (
            "password: \"my long passphrase with spaces\"",
            "passphrase with spaces",
        ),
        ("Password=abc123;Server=db01", "abc123"),
        (
            "AccountKey=abcdefghijklmnopqrstuvwxyz0123456789ABCD==;EndpointSuffix=core",
            "abcdefghijklmnopqrstuvwxyz0123456789ABCD",
        ),
    ] {
        masked(text, secret);
        // The name stays, so a reader knows what was masked.
        let name = text
            .trim_start_matches("5: ")
            .trim_start_matches("export ")
            .split(['=', ':'])
            .next()
            .unwrap()
            .trim();
        assert!(
            redact(text).contains(
                name.trim_start_matches(|c: char| c == ' '
                    || c.is_ascii_digit()
                    || "|:-".contains(c))
            ),
            "{text}"
        );
    }
}

#[test]
fn non_secret_assignments_stay_readable() {
    for t in [
        "HOME=/home/user",
        "PATH=/usr/bin:/bin",
        "IDENTITY_TOKEN=\"bailu\"",
        "--override-tensor per_layer_token_embd.weight=CPU",
        "runtime.token=\"local\"",
        "{\"token\": \"CPU\"}",
        "token: CPU",
        "KEYBOARD=notsecret",
        "PASSAGE=notsecret",
        "SSH_AUTH_SOCK=$HOME/.ssh/agent.sock",
        "SSH_AUTH_SOCK=$XDG_RUNTIME_DIR/ssh-agent.$USER.sock",
        "SSH_AUTH_SOCK=/run/user/$UID/keyring/ssh",
        "export SSH_AUTH_SOCK=$(gpgconf --list-dirs agent-ssh-socket)",
        "DOCKER_AUTH_CONFIG=/home/u/.docker",
        "DOCKER_AUTH_CONFIG=/home/u/.docker/MyProject2024Build.d/config.json",
        "MY_KEY_PATH=~/.ssh/id_rsa",
        "SECRET_DIR=/etc",
        "redact_secrets: true",
        "  redact_secrets: false",
        "api_key: null",
        "REDACT_SECRETS=False",
        "\"token\": \"none\"",
        "api_key: \"<your key>\"",
        "api_key: \"${API_KEY}\"",
        "password: \"\"",
        "Secretary: \"J. Smith\"",
        "api_key: 'process.env.OPENAI_API_KEY'",
        "passwordless: true",
        "passwordless=true",
        "{\"token_count\": 12}",
        "{\"password_policy\": \"strict-min12\"}",
        "api_key_env: OPEN_ROUTER_KEY",
        "llm.api_key_env=TAVILY_API_KEY",
        "token = get_token()",
        "password = other.field",
        "let key = 12345;",
        "max_tokens: 4096",
        "token_limit=100000",
        "monkey=banana",
        "the cookie: is a browser feature",
        "Cookie.set(\"name\", value)",
        "keys: [a, b, c]",
        "auth: required",
    ] {
        unchanged(t);
    }
}

#[test]
fn a_form_body_is_masked_pair_by_pair() {
    let out = redact("password=mysecret&username=bob&token=opaqueValueXYZ123456789");
    assert!(!out.contains("mysecret") && !out.contains("opaqueValue"));
    assert!(out.contains("username=bob"));
}

#[test]
fn a_secret_flag_is_masked_whatever_its_spelling() {
    for (cmd, secret) in [
        ("mytool --password hunter2xyz run", "hunter2xyz"),
        ("mytool --password=hunter2xyz run", "hunter2xyz"),
        ("mytool --token \"abc def ghi123\" run", "ghi123"),
        (
            "mytool --api-key 'sk-live-0123456789abcdef' x",
            "0123456789abcdef",
        ),
        ("mytool --client_secret abcdef12 x", "abcdef12"),
        ("mytool -password hunter2xyz", "hunter2xyz"),
        (
            "docker login -u bob -p hunter2xyz registry.example.com",
            "hunter2xyz",
        ),
        ("curl -u bob:hunter2xyz https://example.com", "hunter2xyz"),
        (
            "curl --user bob:hunter2xyz https://example.com",
            "hunter2xyz",
        ),
    ] {
        masked(cmd, secret);
    }
    for cmd in [
        "mytool --password-file /etc/pw run",
        "mytool --token $TOKEN run",
        "mytool --token 5 run",
        "mytool --token --verbose",
        "git checkout --track origin/main",
        "ls -p /tmp",
        "docker login --help",
        "curl -u bob https://example.com",
    ] {
        unchanged(cmd);
    }
}

// ------------------------------------------------------------ en-têtes, URL, JWT, PEM, etc.

#[test]
fn authorization_headers_are_masked_and_prose_is_kept() {
    let cred = "opaqueCred3ntialValue0123456789";
    for line in [
        format!("Authorization: Bearer {cred}"),
        format!("authorization: bearer {cred}"),
        format!("AUTHORIZATION: Basic {cred}"),
        format!("Authorization: Token {cred}"),
        format!("Proxy-Authorization: Basic {cred}"),
        format!("curl -H \"Authorization: Bearer {cred}\" https://x"),
        format!("curl -H 'Authorization: Bot {cred}' https://x").replace("Bot", "Token"),
        format!("curl -H \"Authorization: {cred}\""),
        format!("curl -H \"Authorization: token:{cred}\""),
        format!("{{\"Authorization\": \"Bearer {cred}\"}}"),
        format!("token: Bearer {cred}"),
        "Authorization: Basic dXNlcjpwYXNzd29yZA==".to_string(),
    ] {
        let out = redact(&line);
        assert!(
            !out.contains(cred) && !out.contains("dXNlcjp"),
            "{line} -> {out}"
        );
        assert_eq!(
            line.matches('"').count(),
            out.matches('"').count(),
            "quotes kept: {out}"
        );
    }
    for t in [
        "    \"authorization: bearer \",",
        "    \"authorization: bot \",",
        "Authorization: Basic",
        "proxy-authorization: token",
        "Send the `Authorization: Bearer` header.",
        "(Proxy-Authorization: Basic)",
        "Authorization: Token;",
        "The authorization step is required",
        "bearer of bad news and other short words",
    ] {
        unchanged(t);
    }
}

#[test]
fn bearer_sweep_folds_case_but_not_the_english_word() {
    let token = format!("Opaque{}", "9".repeat(24));
    for scheme in ["Bearer", "BEARER", "bEaReR"] {
        let out = redact(&format!("token: {scheme} {token}"));
        assert!(!out.contains(&token), "{out}");
    }
    unchanged("the bearer of this letter is trusted");
}

#[test]
fn api_key_and_cookie_headers_are_masked_to_the_end_of_the_value() {
    for name in [
        "x-api-key",
        "X-Api-Key",
        "api-key",
        "X-Goog-Api-Key",
        "x-auth-token",
    ] {
        let out = redact(&format!("{name}: abc123def456ghi789"));
        assert_eq!(out, format!("{name}: {MASK}"));
        let curl = redact(&format!("curl -H '{name}: abc123def456ghi789' https://x"));
        assert_eq!(curl, format!("curl -H '{name}: {MASK}' https://x"));
    }
    let value = "sid=opaque-session-secret-1234567890; second=another-credential";
    for name in ["Cookie", "sEt-CoOkIe"] {
        let raw = format!("{name}: {value}\nX-Trace: unchanged");
        assert_eq!(redact(&raw), format!("{name}: {MASK}\nX-Trace: unchanged"));
        let curl = format!("curl --header \"{name}: {value}\" https://example.com/path");
        assert_eq!(
            redact(&curl),
            format!("curl --header \"{name}: {MASK}\" https://example.com/path")
        );
    }
}

#[test]
fn json_headers_stay_parseable_and_do_not_leak() {
    for name in ["x-api-key", "X-Goog-Api-Key", "Cookie", "Set-Cookie"] {
        for value in [
            "abcd=\"opaque-session-secret-1234567890\"; Path=/",
            "s=short\"value",
            "opaque\\session\\credential1234567890",
        ] {
            let payload = json!({"headers": {name: value}, "model": "example", "messages": []});
            let out = redact(&payload.to_string());
            let back: serde_json::Value = serde_json::from_str(&out).expect("still valid JSON");
            assert_ne!(back["headers"][name], json!(value), "{name} {value}");
            assert!(!out.contains("opaque-session-secret"), "{out}");
            assert!(!out.contains("credential1234567890"), "{out}");
            assert_eq!(back["model"], "example");
        }
    }
}

#[test]
fn urls_with_credentials_or_secret_parameters() {
    masked(
        "git clone https://bob:hunter2xyz@github.com/x/y.git",
        "hunter2xyz",
    );
    masked(
        "postgres://app:s3cr3tpass@db.internal:5432/app",
        "s3cr3tpass",
    );
    masked("postgresql://app:p%40ss%3Aword@db/app", "p%40ss");
    masked("mysql://root:rootpw@127.0.0.1/db", "rootpw");
    masked(
        "mongodb+srv://user:Passw0rd@cluster0.mongodb.net/db",
        "Passw0rd",
    );
    masked("redis://:hunter2xyz@cache:6379/0", "hunter2xyz");
    masked("amqps://guest:guestpass@mq/vh", "guestpass");
    masked(
        "https://x-access-token:ghs_Ab3dE5gH7jK9mN1pQ3sT5v@github.com/o/r",
        "Ab3dE5gH7jK9",
    );
    // A bare token as user name (git remotes) is masked; a plain user name is not.
    masked(
        "git remote add o https://ghp1234567890abcdefghijKLMN@github.com/o/r",
        "ghp1234567890",
    );
    unchanged("ssh://deploy@example.com/srv");
    unchanged("ssh://deployment-account-name@example.com/srv");
    unchanged("mailto:bob@example.com");
    unchanged("see https://example.com/users/bob@example.com/profile");
    // Query parameters that hold credentials.
    masked(
        "GET /v1/x?access_token=abcdef0123456789&limit=5",
        "abcdef0123456789",
    );
    masked("https://x/y?api_key=abcdef&z=1", "abcdef");
    masked(
        "https://x/y?z=1&signature=0123456789abcdef",
        "0123456789abcdef",
    );
    masked(
        "https://s.blob.core.windows.net/c?sv=2020&sig=AbCdEf%2Bgh123",
        "AbCdEf%2Bgh123",
    );
    masked(
        "https://x/y?key=AIzaSyA1b2C3d4E5f6G7h8I9j0K1l2M3n4",
        "A1b2C3d4",
    );
    let kept = redact("https://x/y?api_key=abcdef&z=1");
    assert!(kept.contains("&z=1"), "{kept}");
    // Ordinary web URLs, an OAuth callback `code` and short `key=` pass through.
    unchanged("https://example.com/cb?code=abc123&state=xyz");
    unchanged("https://example.com/?key=value&page=2");
    unchanged("https://example.com/search?q=token+bucket&sort=asc");
    unchanged("https://user@example.com/path");
}

#[test]
fn jwt_pem_and_chat_tokens() {
    let jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4ifQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";
    assert_eq!(redact(jwt), MASK);
    assert_eq!(redact(&format!("tok={jwt}.")), format!("tok={MASK}."));
    // Two-part JWT (no signature).
    let two = "eyJhbGciOiJub25lIn0.eyJzdWIiOiIxMjM0NTY3ODkwIn0";
    assert!(!redact(&format!("jwt {two} end")).contains("eyJzdWIi"));
    unchanged("eyJ is a prefix of base64 JSON");

    let pem = "-----BEGIN RSA PRIVATE KEY-----\nMIIEpAIBAAKCAQEA0Z3VS5JJcds3xfn/ygWyF8PbnGy0AHB7MhgH\nabc\n-----END RSA PRIVATE KEY-----";
    for text in [
        pem.to_string(),
        format!("before\n{pem}\nafter"),
        pem.replace("RSA ", "OPENSSH "),
        pem.replace("RSA ", "EC "),
        pem.replace("RSA ", ""),
        "-----BEGIN PGP PRIVATE KEY BLOCK-----\nlQOYBF...\n-----END PGP PRIVATE KEY BLOCK-----"
            .to_string(),
    ] {
        let out = redact(&text);
        assert!(
            !out.contains("MIIEpA") && !out.contains("lQOYBF") && !out.contains("Z3VS5JJ"),
            "{out}"
        );
    }
    assert!(redact(&format!("before\n{pem}\nafter")).starts_with("before\n"));
    assert!(redact(&format!("before\n{pem}\nafter")).ends_with("\nafter"));
    // An unterminated block (a truncated read) is masked to the end.
    let cut = redact("x\n-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC");
    assert!(!cut.contains("MIIEvQ") && cut.starts_with("x\n"));
    unchanged("-----BEGIN CERTIFICATE-----\nMIIC\n-----END CERTIFICATE-----");
    unchanged("-----BEGIN PUBLIC KEY-----\nMIIB\n-----END PUBLIC KEY-----");

    // Telegram, Discord, webhooks.
    masked(
        "bot123456789:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw9",
        "AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw9",
    );
    masked(
        "token 123456789:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw9 end",
        "AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw9",
    );
    unchanged("call 123456789:short now");
    unchanged("ratio 1234567890123456789 and 12345678:abc");
    let discord = "MTk4NjIyNDgzNDcxOTI1MjQ4.Cl2FMQ.ZnCjm1XVW7vRze4b7Cq4se7kKWs";
    masked(
        &format!("bot {discord} ready"),
        "ZnCjm1XVW7vRze4b7Cq4se7kKWs",
    );
    masked(
        "POST https://hooks.slack.com/services/T01234567/B01234567/AbCdEfGhIjKlMnOpQrStUvWx",
        "AbCdEfGhIjKlMnOpQrStUvWx",
    );
    masked(
        "https://discord.com/api/webhooks/123456789012345678/AbCdEfGhIjKlMnOpQrStUvWxYz0123456789",
        "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789",
    );
    unchanged("https://discord.com/channels/123456789012345678/987654321098765432");
}

#[test]
fn invisible_characters_and_escapes_cannot_split_a_token() {
    let k = "ghp_Lx7zP2mX9vLk4nRt8wYb1cDf6gHj3sA0";
    for split in ["\u{200b}", "\u{feff}", "\u{2060}", "\x1b[0m"] {
        let (a, b) = k.split_at(12);
        let out = redact(&format!("x {a}{split}{b} y"));
        assert!(!out.contains("nRt8wYb1"), "{split:?}: {out:?}");
    }
}

// ------------------------------------------------------------ valeurs connues

#[test]
fn known_values_are_masked_wherever_they_appear() {
    let known = vec![
        "Zr4kWq8mNp2x".to_string(),
        "opaque-vendor-credential-123456".to_string(),
    ];
    let text = "a Zr4kWq8mNp2x b opaque-vendor-credential-123456 c Zr4kWq8mNp2x";
    assert_eq!(
        redact_known(text, &known),
        format!("a {MASK} b {MASK} c {MASK}")
    );
    // No shape matches these: only the exact value does.
    assert_eq!(redact(text), text);
    assert_eq!(
        redact_with(text, &known),
        format!("a {MASK} b {MASK} c {MASK}")
    );
}

#[test]
fn short_known_values_stay_readable_and_overlaps_mask_whole() {
    let long = "opaque-vendor-credential-123456";
    let longer = format!("{long}Xy9");
    let known = vec![
        "k3y-4".to_string(),
        "abc".to_string(),
        long.to_string(),
        longer.clone(),
    ];
    assert_eq!(redact_known("port k3y-4 abc", &known), "port k3y-4 abc");
    const _: () = assert!(MIN_KNOWN_LEN > 5);
    // The longer value wins; no tail of it is left behind.
    assert_eq!(
        redact_known(&format!("x {longer}"), &known),
        format!("x {MASK}")
    );
    // A value that is a prefix of the text still masks its own occurrence.
    assert_eq!(
        redact_known(&format!("x {long}"), &known),
        format!("x {MASK}")
    );
}

#[test]
fn known_values_are_masked_in_their_json_serialised_form_and_when_multiline() {
    let value = "Qw3\"rT9\\yU7iO1p";
    let known = vec![
        value.to_string(),
        "-----line-one\nline-two-----".to_string(),
    ];
    let wire =
        json!({"out": format!("pw {value}"), "pem": "-----line-one\nline-two-----"}).to_string();
    let out = redact_known(&wire, &known);
    assert!(!out.contains("yU7iO1p"), "{out}");
    assert!(!out.contains("line-two"), "{out}");
    assert!(
        serde_json::from_str::<serde_json::Value>(&out).is_ok(),
        "{out}"
    );
    assert!(!redact_known("cert -----line-one\nline-two-----", &known).contains("line-two"));
}

#[test]
fn ordinary_words_are_not_scrubbed_when_the_known_list_is_empty() {
    assert_eq!(
        redact_known("password auth on localhost via bitwarden", &[]),
        "password auth on localhost via bitwarden"
    );
}

// ------------------------------------------------------------ JSON

#[test]
fn redact_json_masks_strings_and_values_under_secret_names() {
    let known = vec!["known-secret-value-1".to_string()];
    let v = json!({
        "api_key": "whatever",
        "note": "uses known-secret-value-1 and ghp_Ab3dE5gH7jK9mN1pQ3sT5vX7zB9dF1hJ3kL5",
        "nested": [{"password": "hunter2"}, {"token_count": 12}, "plain text"],
        "api_key_env": "OPEN_ROUTER_KEY",
        "n": 5,
        "ok": true
    });
    let out = redact_json(&v, &known);
    assert_eq!(out["api_key"], MASK);
    assert!(!out["note"].as_str().unwrap().contains("known-secret"));
    assert!(!out["note"].as_str().unwrap().contains("Ab3dE5"));
    assert_eq!(out["nested"][0]["password"], MASK);
    assert_eq!(out["nested"][1]["token_count"], 12);
    assert_eq!(out["nested"][2], "plain text");
    assert_eq!(out["api_key_env"], "OPEN_ROUTER_KEY");
    assert_eq!(out["n"], 5);
    // Depth is bounded.
    let mut deep = json!("leaf");
    for _ in 0..200 {
        deep = json!([deep]);
    }
    assert!(redact_json(&deep, &[])
        .to_string()
        .contains("nesting limit"));
}

// ------------------------------------------------------------ non-régression : le texte normal

#[test]
fn ordinary_technical_text_is_not_altered() {
    let corpus = [
        "The quick brown fox jumps over the lazy dog.",
        "fn main() { let token = lexer.next_token(); println!(\"{token:?}\"); }",
        "error[E0308]: mismatched types\n  --> src/main.rs:12:5\n   |\n12 |     let x: u32 = \"a\";",
        "commit 3f786850e387550fdab836ed7e6dc881de23001b\nAuthor: A <a@example.com>\nDate:   Mon Jan 1 00:00:00 2024",
        "550e8400-e29b-41d4-a716-446655440000",
        "sha256:2c26b46b68ffc68ff99b453c1d30413413422d706483bfa0f98a5e886266e7ae",
        "https://docs.rs/regex/1.10.0/regex/struct.Regex.html#method.replace_all",
        "/home/user/project/src/lib.rs:42:7: warning: unused variable `key`",
        "SELECT id, name FROM users WHERE email = 'a@b.c' AND age > 30;",
        "{\"id\": 1, \"name\": \"Ada\", \"tags\": [\"a\", \"b\"], \"nested\": {\"x\": 1.5}}",
        "# Heading\n\n- item one\n- item two with `code`\n\n> quote\n",
        "2024-01-01T12:00:00Z INFO server started on 127.0.0.1:8080 pid=1234",
        "Compiling neo-core v0.1.0 (/home/user/crates/core)\n    Finished dev profile",
        "the password policy requires 12 characters; reset your password at the portal",
        "Use the token bucket algorithm; the key insight is that keys are hashed.",
        "docker run -it --rm -p 8080:80 -v $PWD:/app ubuntu:24.04 bash",
        "git log --oneline -n 5 --author=alice",
        "export PATH=$HOME/bin:$PATH",
        "Tokens: 1523 in, 412 out. Cost: $0.0123",
        "ssh-keygen -t ed25519 -C \"me@example.com\" -f ~/.ssh/id_ed25519",
        "0123456789abcdef0123456789abcdef",
        "user_id=42 session=abc request_id=7f3a",
        "Привет, мир! 你好，世界。 こんにちは",
    ];
    for t in corpus {
        unchanged(t);
    }
    let all = corpus.join("\n\n");
    assert_eq!(redact(&all), all);
}

#[test]
fn a_mixed_block_masks_only_the_secret_lines() {
    let block = "building...\nOPENAI_API_KEY=sk-proj-abc123def456ghi789jkl012mno345\nPATH=/usr/bin\ndone in 3s";
    let out = redact(block);
    assert_eq!(
        out,
        format!("building...\nOPENAI_API_KEY={MASK}\nPATH=/usr/bin\ndone in 3s")
    );
}

// ------------------------------------------------------------ coût borné

fn within(limit: Duration, f: impl FnOnce()) {
    let t = Instant::now();
    f();
    assert!(t.elapsed() < limit, "took {:?}", t.elapsed());
}

#[test]
fn pathological_inputs_run_in_linear_time() {
    let l = Duration::from_secs(10);
    within(l, || {
        redact(&"1".repeat(200_000));
    });
    within(l, || {
        redact(&format!("{}=", "a.".repeat(50_000)));
    });
    within(l, || {
        redact(&format!("password{}", "=".repeat(100_000)));
    });
    within(l, || {
        redact(&"my-sk-a.\n".repeat(11_112));
    });
    within(l, || {
        redact(&format!("\"{}", "a\\".repeat(100_000)));
    });
    within(l, || {
        redact(&"token: \"".repeat(20_000));
    });
    within(l, || {
        redact(&"https://".repeat(30_000));
    });
    within(l, || {
        redact(&"Authorization: ".repeat(20_000));
    });
    within(l, || {
        redact(&"-----BEGIN PRIVATE KEY-----".repeat(5_000));
    });
    within(l, || {
        redact(&"a".repeat(1_000_000));
    });
}

#[test]
fn a_text_over_the_bound_is_cut_with_a_marker_never_passed_unscanned() {
    let secret = "ghp_Ab3dE5gH7jK9mN1pQ3sT5vX7zB9dF1hJ3kL5";
    let mut big = "x".repeat(MAX_REDACT_BYTES + 10);
    big.push_str(secret);
    let out = redact(&big);
    assert!(!out.contains("Ab3dE5"));
    assert!(out.contains("withheld"));
    assert!(out.len() <= MAX_REDACT_BYTES + 200);
    let out = redact_with(&big, &[secret.to_string()]);
    assert!(!out.contains("Ab3dE5"));
}

#[test]
fn credential_store_files_are_masked() {
    use neo_core::redact::redact;
    for (text, secret) in [
        (
            "machine example.com login bob password hunter2secret",
            "hunter2secret",
        ),
        (
            "db.example.com:5432:mydb:bob:hunter2secret",
            "hunter2secret",
        ),
        ("localhost:*:*:bob:hunter2secret", "hunter2secret"),
        (
            "aws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            "wJalrXUtnFEMI",
        ),
        (
            "AWS_SECRET_ACCESS_KEY=\"wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY\"",
            "wJalrXUtnFEMI",
        ),
    ] {
        let out = redact(text);
        assert!(!out.contains(secret), "{text} -> {out}");
    }
    // Prose with colons is left alone.
    assert_eq!(redact("note: a:b:c:d:e"), "note: a:b:c:d:e");
}
