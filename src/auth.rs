use std::collections::VecDeque;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::{Algorithm, Argon2, Params, Version};
use sha2::{Digest, Sha256};

use crate::now;
use crate::store::{Result, Store};

const PASSWORD: &str = "password";
const MIN_PASSWORD: usize = 10;
const TRIES_PER_MINUTE: usize = 10;

pub struct Auth {
    store: Store,
    tries: Mutex<VecDeque<(Instant, IpAddr)>>,
    /// sessions that couldn't be saved (disk full): token hash + the password hash it belongs to
    unsaved: Mutex<Vec<([u8; 32], String)>>,
    /// 7 mb per hash, so one at a time
    hashing: tokio::sync::Mutex<()>,
}

#[derive(Debug)]
pub enum Refused {
    TooManyTries,
    AlreadySetUp,
    NotSetUp,
    ShortPassword,
    WrongPassword,
    Broken,
}

impl From<crate::store::StoreError> for Refused {
    fn from(error: crate::store::StoreError) -> Self {
        eprintln!("blups: {error}");
        Self::Broken
    }
}

impl Auth {
    pub fn new(store: Store) -> Self {
        Self { store, tries: Mutex::default(), unsaved: Mutex::default(), hashing: Default::default() }
    }

    pub async fn is_set_up(&self) -> Result<bool> {
        self.db(|store| Ok(store.secret(PASSWORD)?.is_some())).await
    }

    /// used by the cli, logs everyone out
    pub async fn set_password(&self, password: &str) -> std::result::Result<(), Refused> {
        let hash = new_hash(password).await?;
        self.db(move |store| {
            store.clear_sessions()?;
            store.set_secret(PASSWORD, Some(&hash))
        })
        .await?;
        Ok(())
    }

    /// first visitor sets the password
    pub async fn set_up(&self, password: &str, from: IpAddr) -> std::result::Result<String, Refused> {
        self.count_try(from)?;
        let _guard = self.hashing.lock().await;
        if self.is_set_up().await? {
            return Err(Refused::AlreadySetUp);
        }
        let hash = new_hash(password).await?;
        self.db(move |store| store.set_secret(PASSWORD, Some(&hash))).await?;
        Ok(self.new_session().await?)
    }

    pub async fn log_in(&self, password: &str, from: IpAddr) -> std::result::Result<String, Refused> {
        self.count_try(from)?;
        let _guard = self.hashing.lock().await;
        self.verify(password).await?;
        Ok(self.new_session().await?)
    }

    pub async fn change_password(
        &self,
        current: &str,
        password: &str,
        token: &str,
        from: IpAddr,
    ) -> std::result::Result<(), Refused> {
        self.count_try(from)?;
        let _guard = self.hashing.lock().await;
        self.verify(current).await?;
        let hash = new_hash(password).await?;
        let token = digest(token);
        // sessions first: if the second write fails, nobody stays logged in who shouldn't
        self.db(move |store| {
            store.remove_other_sessions(&token)?;
            store.set_secret(PASSWORD, Some(&hash))
        })
        .await?;
        Ok(())
    }

    async fn verify(&self, password: &str) -> std::result::Result<(), Refused> {
        let hash = self.db(|store| store.secret(PASSWORD)).await?.ok_or(Refused::NotSetUp)?;
        let password = password.to_string();
        let right = blocking(move || Ok(argon2()?.verify_password(password.as_bytes(), hash.as_str()).is_ok())).await?;
        if right { Ok(()) } else { Err(Refused::WrongPassword) }
    }

    async fn new_session(&self) -> Result<String> {
        let mut random = [0; 32];
        getrandom::fill(&mut random)?;
        let token = hex(&random);
        let hashed = digest(&token);
        let added = self
            .db(move |store| match store.add_session(&hashed, now()) {
                Ok(()) => Ok(None),
                Err(error) => Ok(Some(store.secret(PASSWORD)?.ok_or(error)?)),
            })
            .await?;
        if let Some(hash) = added {
            self.unsaved.lock().unwrap().push((hashed, hash));
        }
        Ok(token)
    }

    pub async fn knows(&self, token: &str) -> bool {
        let token = digest(token);
        if self.db(move |store| store.has_session(&token, now())).await.unwrap_or(false) {
            return true;
        }
        let hash = self.unsaved.lock().unwrap().iter().find(|(known, _)| *known == token).map(|(_, hash)| hash.clone());
        let Some(hash) = hash else { return false };
        // a password change ends these too, even from another process
        self.db(|store| store.secret(PASSWORD)).await.is_ok_and(|now| now.as_ref() == Some(&hash))
    }

    pub async fn log_out(&self, token: &str) -> Result<()> {
        let token = digest(token);
        let removed = {
            let mut unsaved = self.unsaved.lock().unwrap();
            unsaved.iter().position(|(known, _)| *known == token).map(|place| unsaved.swap_remove(place))
        };
        if removed.is_some() {
            return Ok(());
        }
        self.db(move |store| store.remove_session(&token)).await
    }

    async fn db<T: Send + 'static>(&self, work: impl FnOnce(&Store) -> Result<T> + Send + 'static) -> Result<T> {
        let store = self.store.clone();
        blocking(move || work(&store)).await
    }

    /// per visitor, otherwise a stranger could lock the owner out
    fn count_try(&self, from: IpAddr) -> std::result::Result<(), Refused> {
        let mut tries = self.tries.lock().unwrap();
        while tries.front().is_some_and(|(at, _)| at.elapsed() > Duration::from_secs(60)) {
            tries.pop_front();
        }
        if tries.iter().filter(|(_, ip)| *ip == from).count() >= TRIES_PER_MINUTE {
            return Err(Refused::TooManyTries);
        }
        tries.push_back((Instant::now(), from));
        Ok(())
    }
}

/// owasp minimum: 7 mib, 5 passes
fn argon2() -> Result<Argon2<'static>> {
    let params = Params::new(7 * 1024, 5, 1, None).map_err(|error| error.to_string())?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

async fn new_hash(password: &str) -> std::result::Result<String, Refused> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(Refused::ShortPassword);
    }
    let password = password.to_string();
    Ok(blocking(move || Ok(argon2()?.hash_password(password.as_bytes())?.to_string())).await?)
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await?
}

fn digest(text: &str) -> [u8; 32] {
    Sha256::digest(text.as_bytes()).into()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

    fn auth() -> (tempfile::TempDir, Auth) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        (dir, Auth::new(store))
    }

    #[tokio::test]
    async fn hash_settings() {
        let (_dir, auth) = auth();
        auth.set_up("correct horse", HOME).await.unwrap();
        let hash = auth.store.secret(PASSWORD).unwrap().unwrap();
        assert!(hash.starts_with("$argon2id$v=19$m=7168,t=5,p=1$"), "{hash}");
    }

    #[tokio::test]
    async fn one_hash_at_a_time() {
        let (_dir, auth) = auth();
        auth.set_up("correct horse", HOME).await.unwrap();
        let busy = auth.hashing.lock().await;
        let mut login = std::pin::pin!(auth.log_in("correct horse", HOME));
        assert!(tokio::time::timeout(std::time::Duration::from_millis(300), &mut login).await.is_err());
        drop(busy);
        assert!(login.await.is_ok());
    }

    #[tokio::test]
    async fn a_login_that_cannot_be_saved_ends_with_the_password() {
        let (dir, auth) = auth();
        auth.set_up("correct horse", HOME).await.unwrap();
        let db = rusqlite::Connection::open(dir.path().join("blups.db")).unwrap();
        db.execute_batch("DROP TABLE sessions").unwrap();
        let token = auth.log_in("correct horse", HOME).await.unwrap();
        assert!(auth.knows(&token).await && !auth.knows("made up").await);
        // set-password runs in another process
        auth.store.set_secret(PASSWORD, None).unwrap();
        assert!(!auth.knows(&token).await);

        auth.set_up("another one", HOME).await.unwrap();
        let token = auth.log_in("another one", HOME).await.unwrap();
        auth.log_out(&token).await.unwrap();
        assert!(!auth.knows(&token).await);
    }

    #[tokio::test]
    async fn tokens_are_stored_as_hashes() {
        let (_dir, auth) = auth();
        let token = auth.new_session().await.unwrap();
        assert_eq!(token.len(), 64);
        assert!(auth.knows(&token).await);
        assert!(!auth.store.has_session(token.as_bytes(), now()).unwrap());
        assert!(!auth.knows(&auth.new_session().await.unwrap()[1..]).await);
    }
}
