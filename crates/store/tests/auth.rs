//! Token rows of `store::auth`: atomic refresh rotation, family revocation, purge.

use neo_store::{NewToken, RotatedTokens, Rotation, Store, StoreError, TokenKind};

fn h(n: u8) -> String {
    // A well-formed SHA-256 hex digest (64 lowercase hex chars).
    format!("{n:02x}").repeat(32)
}

fn tok(hash: String, kind: TokenKind, family: &str, issued_at: i64, expires_at: i64) -> NewToken {
    NewToken {
        hash,
        kind,
        family_id: family.into(),
        login: "alice@example.com".into(),
        issued_at,
        expires_at,
    }
}

async fn store(dir: &tempfile::TempDir) -> Store {
    Store::open(&dir.path().join("neo.db")).unwrap()
}

async fn seed(s: &Store) {
    s.insert_auth_tokens(vec![
        tok(h(1), TokenKind::Access, "fam", 1000, 2000),
        tok(h(2), TokenKind::Refresh, "fam", 1000, 9000),
    ])
    .await
    .unwrap();
}

fn next(a: u8, r: u8) -> RotatedTokens {
    RotatedTokens {
        access_hash: h(a),
        access_expires_at: 3000,
        refresh_hash: h(r),
        refresh_expires_at: 10_000,
    }
}

#[tokio::test]
async fn rotation_marks_old_and_inserts_new_in_the_same_family() {
    let dir = tempfile::tempdir().unwrap();
    let s = store(&dir).await;
    seed(&s).await;

    let out = s
        .rotate_refresh_token(&h(2), 1500, next(3, 4))
        .await
        .unwrap();
    assert_eq!(
        out,
        Rotation::Rotated {
            login: "alice@example.com".into(),
            family_id: "fam".into()
        }
    );
    let old = s.get_auth_token(&h(2)).await.unwrap().unwrap();
    assert!(old.rotated && !old.revoked);
    let new_r = s.get_auth_token(&h(4)).await.unwrap().unwrap();
    assert_eq!(new_r.kind, TokenKind::Refresh);
    assert_eq!(new_r.family_id, "fam");
    assert_eq!((new_r.issued_at, new_r.expires_at), (1500, 10_000));
    let new_a = s.get_auth_token(&h(3)).await.unwrap().unwrap();
    assert_eq!(new_a.kind, TokenKind::Access);
    assert_eq!(new_a.login, "alice@example.com");
}

#[tokio::test]
async fn reusing_a_rotated_token_revokes_the_whole_family() {
    let dir = tempfile::tempdir().unwrap();
    let s = store(&dir).await;
    seed(&s).await;
    s.rotate_refresh_token(&h(2), 1500, next(3, 4))
        .await
        .unwrap();

    let out = s
        .rotate_refresh_token(&h(2), 1600, next(5, 6))
        .await
        .unwrap();
    assert_eq!(
        out,
        Rotation::Reused {
            family_id: "fam".into()
        }
    );
    for n in 1..=4 {
        let row = s.get_auth_token(&h(n)).await.unwrap().unwrap();
        assert!(row.revoked, "token {n} must be revoked");
    }
    // The replacement of the reused rotation was never inserted.
    assert!(s.get_auth_token(&h(6)).await.unwrap().is_none());
    // The legitimate successor is dead too.
    assert_eq!(
        s.rotate_refresh_token(&h(4), 1700, next(7, 8))
            .await
            .unwrap(),
        Rotation::Revoked
    );
}

#[tokio::test]
async fn concurrent_rotations_of_the_same_token_succeed_exactly_once() {
    let dir = tempfile::tempdir().unwrap();
    let s = store(&dir).await;
    seed(&s).await;
    let mut handles = Vec::new();
    for i in 0..8u8 {
        let s = s.clone();
        handles.push(tokio::spawn(async move {
            s.rotate_refresh_token(&h(2), 1500, next(10 + 2 * i, 11 + 2 * i))
                .await
                .unwrap()
        }));
    }
    let mut rotated = 0;
    for hd in handles {
        if matches!(hd.await.unwrap(), Rotation::Rotated { .. }) {
            rotated += 1;
        }
    }
    assert_eq!(rotated, 1);
}

#[tokio::test]
async fn rotation_rejects_unknown_wrong_kind_expired_and_future_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let s = store(&dir).await;
    seed(&s).await;
    assert_eq!(
        s.rotate_refresh_token(&h(9), 1500, next(3, 4))
            .await
            .unwrap(),
        Rotation::NotFound
    );
    // An access token is not a refresh token.
    assert_eq!(
        s.rotate_refresh_token(&h(1), 1500, next(3, 4))
            .await
            .unwrap(),
        Rotation::NotFound
    );
    assert_eq!(
        s.rotate_refresh_token(&h(2), 9000, next(3, 4))
            .await
            .unwrap(),
        Rotation::Expired
    );
    assert_eq!(
        s.rotate_refresh_token(&h(2), 999, next(3, 4))
            .await
            .unwrap(),
        Rotation::NotYetValid
    );
    // None of the refusals consumed the token.
    let row = s.get_auth_token(&h(2)).await.unwrap().unwrap();
    assert!(!row.rotated && !row.revoked);
    assert!(s.get_auth_token(&h(3)).await.unwrap().is_none());
}

#[tokio::test]
async fn revoke_family_only_touches_that_family() {
    let dir = tempfile::tempdir().unwrap();
    let s = store(&dir).await;
    seed(&s).await;
    s.insert_auth_tokens(vec![tok(h(7), TokenKind::Access, "other", 1000, 2000)])
        .await
        .unwrap();
    assert_eq!(s.revoke_token_family("fam").await.unwrap(), 2);
    assert!(s.get_auth_token(&h(1)).await.unwrap().unwrap().revoked);
    assert!(s.get_auth_token(&h(2)).await.unwrap().unwrap().revoked);
    assert!(!s.get_auth_token(&h(7)).await.unwrap().unwrap().revoked);
}

#[tokio::test]
async fn purge_expired_deletes_rows_whose_expiry_is_reached() {
    let dir = tempfile::tempdir().unwrap();
    let s = store(&dir).await;
    seed(&s).await;
    assert_eq!(s.purge_expired_tokens(1999).await.unwrap(), 0);
    assert_eq!(s.purge_expired_tokens(2000).await.unwrap(), 1);
    assert!(s.get_auth_token(&h(1)).await.unwrap().is_none());
    assert!(s.get_auth_token(&h(2)).await.unwrap().is_some());
}

#[tokio::test]
async fn malformed_hashes_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let s = store(&dir).await;
    // A raw base64url token (43 chars) must never land in the hash column.
    let raw = "q3v0Wq2Yb7m3mKq1yXJm8wq3v0Wq2Yb7m3mKq1yXJm8".to_string();
    let err = s
        .insert_auth_tokens(vec![tok(raw, TokenKind::Access, "f", 1, 2)])
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::InvalidContent(_)));
    let upper = "AB".repeat(32);
    assert!(s
        .insert_auth_tokens(vec![tok(upper, TokenKind::Access, "f", 1, 2)])
        .await
        .is_err());
}

#[tokio::test]
async fn insert_is_all_or_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let s = store(&dir).await;
    seed(&s).await;
    // Second row collides with an existing hash: the first must not survive.
    let err = s
        .insert_auth_tokens(vec![
            tok(h(5), TokenKind::Access, "x", 1, 2),
            tok(h(1), TokenKind::Access, "x", 1, 2),
        ])
        .await;
    assert!(err.is_err());
    assert!(s.get_auth_token(&h(5)).await.unwrap().is_none());
}
