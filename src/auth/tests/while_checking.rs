//! What happens when the password or a session changes while a password is being checked,
//! which takes long (`design/storage.md`, "Checked again after hashing").
//!
//! The order is certain, not a matter of luck: the other change is made in a transaction that
//! is opened first and stays open until the check has begun ([`meanwhile`]). Until it is
//! saved, the tested call can read, and sees the state before it, but can't write.

use std::{future::Future, sync::mpsc::channel, time::Duration};

use crate::storage::file::Storage;

use super::{harness::new_session, *};
use crate::{
    reminders::store::SUBSCRIPTIONS,
    storage::{StorageError, WriteText as _, file::Writing},
};

/// Bound of everything in these tests, so that a bug fails the test instead of stopping it.
const LIMIT: Duration = Duration::from_secs(60);

/// Runs `call`, and saves `change` after `checks` password checks have begun in it and before
/// it can write anything. Returns the result of `call`.
async fn meanwhile<T>(
    s: &AuthState,
    checks: usize,
    change: impl FnOnce(&mut Writing) -> Result<(), StorageError> + Send + 'static,
    call: impl Future<Output = T>,
) -> T {
    let (opened, is_opened) = channel();
    let (save, may_save) = channel();
    let storage = s.storage.clone();
    let changing = tokio::spawn(async move {
        storage
            .write(move |tx| {
                opened.send(()).unwrap();
                change(tx)?;
                may_save.recv_timeout(LIMIT).expect("the check never began");
                Ok::<_, StorageError>(())
            })
            .await
    });
    tokio::task::spawn_blocking(move || is_opened.recv_timeout(LIMIT))
        .await
        .unwrap()
        .unwrap();
    let before = s.passwords.verifications();
    let saving = async {
        while s.passwords.verifications() < before + checks {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        save.send(()).unwrap();
    };
    let both = async { tokio::join!(call, saving) };
    let (result, ()) = tokio::time::timeout(LIMIT, both).await.expect("hang");
    changing.await.unwrap().unwrap();
    result
}

/// Changes the password from [`PASSWORD`] to `new` with the session `token`.
async fn change(s: &AuthState, token: &str, new: &str) -> Result<NewSession, AuthError> {
    service::change_password(s, Some(token), PASSWORD, new, new, IP).await
}

/// The premise of the other tests: a change that has nothing to do with the login doesn't
/// disturb one.
#[tokio::test]
async fn an_unrelated_change_does_not_stop_a_login() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    let unrelated = |tx: &mut Writing| throttle::record_login_failure(tx, IP, clock::now());
    let new = meanwhile(&s, 1, unrelated, login(&s, PASSWORD)).await;
    assert!(authenticate(&storage, &new.unwrap().token).await.is_some());
    assert_eq!(failures(&storage, IP).await, 1);
}

/// The password is changed while the old one is being checked: no session, which would
/// survive "all sessions end". The presented session isn't ended by the failed login.
#[tokio::test]
async fn a_login_fails_when_the_password_is_changed_meanwhile() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    let presented = set_up(&s).await.token;
    let other_hash = s.passwords.hash(OTHER_PASSWORD).await.unwrap();
    let set_other = move |tx: &mut Writing| instance::set_hash(tx, &other_hash, clock::now());
    let attempt = service::login(&s, PASSWORD, IP, Some(&presented));
    let result = meanwhile(&s, 1, set_other, attempt).await;
    assert_eq!(code(result), "invalid");
    assert_eq!(sessions(&storage).await, 1);
    assert!(authenticate(&storage, &presented).await.is_some());
    assert!(login(&s, OTHER_PASSWORD).await.is_ok(), "the change stays");
}

/// `bocka reset-password` while the password is being checked: no session, and the instance
/// stays without a password.
#[tokio::test]
async fn a_login_fails_when_the_password_is_reset_meanwhile() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    let reset = |tx: &mut Writing| {
        instance::clear_hash(tx)?;
        session::delete_all(tx, None, 0).map(drop)
    };
    let result = meanwhile(&s, 1, reset, login(&s, PASSWORD)).await;
    assert_eq!(code(result), "invalid");
    assert_eq!(sessions(&storage).await, 0);
    assert_eq!(stored_hash(&storage).await, None);
}

/// The session of a password change ends (logged out by another device, or expired) while the
/// current password is being checked: refused, and nothing changes.
#[tokio::test]
async fn a_password_change_fails_when_its_session_ends_meanwhile() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    let hash = stored_hash(&storage).await;
    for expires in [false, true] {
        let token = new_session(&storage).await.token;
        let ended = token.clone();
        let end = move |tx: &mut Writing| {
            if !expires {
                return session::delete(tx, &ended).map(drop);
            }
            let key = session::key(&ended);
            let mut session = tx.get(&SESSIONS, &key)?.unwrap();
            session.expires_at = clock::now();
            tx.put(&SESSIONS, &key, &session)
        };
        let result = meanwhile(&s, 1, end, change(&s, &token, OTHER_PASSWORD)).await;
        assert_eq!(code(result), "unauthenticated", "expires: {expires}");
        assert_eq!(stored_hash(&storage).await, hash, "expires: {expires}");
        assert!(authenticate(&storage, &token).await.is_none());
    }
    assert_eq!(
        sessions(&storage).await,
        1,
        "the session of the setup stays"
    );
    assert!(login(&s, PASSWORD).await.is_ok());
}

/// Two password changes from one session, both with a valid session when they begin: exactly
/// one wins, and its password and session are the ones that are kept.
#[tokio::test]
async fn of_two_password_changes_at_once_exactly_one_wins() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    let token = set_up(&s).await.token;
    let passwords = [OTHER_PASSWORD, "third staple horse 43"];
    let both = async {
        tokio::join!(
            change(&s, &token, passwords[0]),
            change(&s, &token, passwords[1])
        )
    };
    let (new, refused, winner) = match meanwhile(&s, 2, |_| Ok(()), both).await {
        (Ok(new), Err(refused)) => (new, refused, 0),
        (Err(refused), Ok(new)) => (new, refused, 1),
        both => panic!("not exactly one: {both:?}"),
    };
    assert_eq!(refused.code(), "unauthenticated");
    assert_eq!(sessions(&storage).await, 1);
    assert!(authenticate(&storage, &new.token).await.is_some());
    assert!(login(&s, passwords[winner]).await.is_ok());
    assert_eq!(code(login(&s, passwords[1 - winner]).await), "invalid");
}

/// Logging out the other devices with a session that has ended changes nothing. The second
/// time another device ends it during the call: it is still valid when the call starts. Which
/// of the two checks of the session finds out is not certain, the pause only makes the second
/// one very likely; the result must be the same.
#[tokio::test]
async fn logging_out_others_with_an_ended_session_changes_nothing() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    change_stored(&storage, |tx| {
        tx.put_text(SUBSCRIPTIONS.name(), "device", "{}")
    })
    .await;
    for during_the_call in [false, true] {
        let token = new_session(&storage).await.token;
        let ended = token.clone();
        let end = move |tx: &mut Writing| session::delete(tx, &ended).map(drop);
        let call = service::logout_others(&s, Some(&token), "", IP);
        let result = if during_the_call {
            let pause = async {
                tokio::time::sleep(Duration::from_millis(200)).await;
                // Counts as a check, which lets `meanwhile` save the end of the session.
                s.passwords.verify(PASSWORD, "no hash").await.unwrap();
            };
            meanwhile(&s, 1, end, async { tokio::join!(call, pause).0 }).await
        } else {
            change_stored(&storage, end).await;
            call.await
        };
        assert_eq!(code(result), "unauthenticated", "{during_the_call}");
        assert_eq!(sessions(&storage).await, 1, "{during_the_call}");
        assert_eq!(stored_texts(&storage, &SUBSCRIPTIONS).await.len(), 1);
    }
}
