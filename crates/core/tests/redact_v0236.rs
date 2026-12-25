//! Familles de masquage ajoutées par upstream v0.23.6 (`fix(redact)`), rejouées contre `redact`.
use neo_core::redact::redact;

const SECRET: &str = "s3cr3tVALUE9876543210abcd";

fn masked(text: &str) -> bool {
    !redact(text).contains(SECRET)
}
fn kept(text: &str, shown: &str) -> bool {
    redact(text).contains(shown)
}

#[test]
fn credential_flags_stay_masked() {
    for t in [
        format!("tool --password {SECRET}"),
        format!("tool --password={SECRET}"),
        format!("tool --token {SECRET} --x 1"),
        format!("run(['tool', '--api-key', '{SECRET}'])"),
        format!("args = [\"--password\", \"{SECRET}\"]"),
        format!("f(x, --token={SECRET})"),
        format!("a,--token {SECRET}"),
        format!("curl -H 'Authorization: Bearer {SECRET}' https://x"),
        format!("mysql -u root --password={SECRET} db"),
        format!("[--password {SECRET}]"),
        format!("x=--secret {SECRET}"),
    ] {
        assert!(masked(&t), "not masked: {t}");
    }
}

#[test]
fn netrc_tokens_with_escapes_stay_masked() {
    for t in [
        format!("machine example.com login bob password {SECRET}"),
        "machine example.com login bob password s3cr3tVALUE\\ 9876543210abcd".to_string(),
        format!("machine example.com\n  login bob\n  password {SECRET}\n"),
    ] {
        let r = redact(&t);
        assert!(
            !r.contains("9876543210abcd") && !r.contains(SECRET),
            "{t} -> {r}"
        );
    }
}

#[test]
fn provider_key_shapes_stay_masked() {
    for t in [
        // SendGrid: key id of 22+ characters, secret of an off length.
        format!("SG.{}.{}", "a".repeat(22), "b".repeat(43)),
        format!("SG.{}.{}", "a".repeat(24), "b".repeat(40)),
        format!("SG.{}.{}", "a".repeat(22), "b".repeat(30)),
        // Google OAuth refresh token.
        "1//0gAbCdEfGhIjKlMnOpQrStUvWxYz0123456789-_abcdefghijklmnopq".to_string(),
        // AWS.
        format!("aws_secret_access_key = {SECRET}"),
        format!("password: {SECRET}"),
        format!("postgresql://user:{SECRET}@host/db"),
        format!("https://host/path?access_token={SECRET}&x=1"),
    ] {
        let r = redact(&t);
        assert!(r != t && !r.contains(SECRET), "not masked: {t} -> {r}");
    }
}

#[test]
fn references_to_a_credential_stay_readable() {
    for (t, shown) in [
        ("tool --password $DB_PASSWORD", "$DB_PASSWORD"),
        ("tool --password ${DB_PASSWORD}", "${DB_PASSWORD}"),
        ("Authorization: Bearer ${API_TOKEN}", "${API_TOKEN}"),
        ("password: ${DB_PASSWORD}", "${DB_PASSWORD}"),
    ] {
        assert!(kept(t, shown), "reference masked: {t} -> {}", redact(t));
    }
}

#[test]
fn dash_prefixed_words_in_prose_are_not_flags() {
    let t = "the well-known--password-less login works";
    assert_eq!(redact(t), t);
    let t = "use the --help flag, then read the token docs";
    assert_eq!(redact(t), t);
}

#[test]
fn a_reference_that_embeds_literal_bytes_is_masked() {
    let t = format!("tool --password ${{DB}}{SECRET}");
    assert!(masked(&t), "{}", redact(&t));
}
