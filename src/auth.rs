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
const CODE: &str = "setup-code";
const MIN_PASSWORD: usize = 10;
const TRIES_PER_MINUTE: usize = 10;
/// no 0/o or 1/l
const ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";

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
    WrongCode,
    ShortPassword,
    WrongPassword,
    Broken,
}

impl From<crate::store::StoreError> for Refused {
    fn from(error: crate::store::StoreError) -> Self {
        eprintln!("blups: login failed: {error}");
        Self::Broken
    }
}

impl Auth {
    pub fn new(store: Store) -> Self {
        Self { store, tries: Mutex::default(), unsaved: Mutex::default(), hashing: Default::default() }
    }

    pub fn is_set_up(&self) -> Result<bool> {
        Ok(self.store.secret(PASSWORD)?.is_some())
    }

    /// only ever printed, whoever has it can set the password
    pub fn new_code(&self) -> Result<String> {
        let mut random = [0; 8];
        getrandom::fill(&mut random)?;
        let code: String = random.iter().map(|byte| ALPHABET[*byte as usize % 32] as char).collect();
        self.store.set_secret(CODE, Some(&hex(&digest(&code))))?;
        Ok(code)
    }

    /// logs everyone out, returns a new setup code
    pub fn reset(&self) -> Result<String> {
        self.store.set_secret(PASSWORD, None)?;
        self.store.clear_sessions()?;
        self.new_code()
    }

    pub async fn set_up(&self, code: &str, password: &str, from: IpAddr) -> std::result::Result<String, Refused> {
        self.count_try(from)?;
        let _alone = self.hashing.lock().await;
        if self.is_set_up()? {
            return Err(Refused::AlreadySetUp);
        }
        // compare digests to avoid timing leaks
        let given = hex(&digest(&code.trim().to_ascii_uppercase()));
        if self.store.secret(CODE)? != Some(given) {
            return Err(Refused::WrongCode);
        }
        if password.chars().count() < MIN_PASSWORD {
            return Err(Refused::ShortPassword);
        }
        let password = password.to_string();
        let hash = blocking(move || Ok(argon2()?.hash_password(password.as_bytes())?.to_string())).await?;
        self.store.set_secret(PASSWORD, Some(&hash))?;
        self.store.set_secret(CODE, None)?;
        Ok(self.new_session()?)
    }

    pub async fn log_in(&self, password: &str, from: IpAddr) -> std::result::Result<String, Refused> {
        self.count_try(from)?;
        let _alone = self.hashing.lock().await;
        let hash = self.store.secret(PASSWORD)?.ok_or(Refused::NotSetUp)?;
        let password = password.to_string();
        let right = blocking(move || Ok(argon2()?.verify_password(password.as_bytes(), hash.as_str()).is_ok())).await?;
        if right { Ok(self.new_session()?) } else { Err(Refused::WrongPassword) }
    }

    fn new_session(&self) -> Result<String> {
        let mut random = [0; 32];
        getrandom::fill(&mut random)?;
        let token = hex(&random);
        if let Err(error) = self.store.add_session(&digest(&token), now()) {
            let hash = self.store.secret(PASSWORD)?.ok_or(error)?;
            self.unsaved.lock().unwrap().push((digest(&token), hash));
        }
        Ok(token)
    }

    pub fn knows(&self, token: &str) -> bool {
        let token = digest(token);
        self.store.has_session(&token, now()).unwrap_or(false) || self.knows_unsaved(&token)
    }

    fn knows_unsaved(&self, token: &[u8; 32]) -> bool {
        let unsaved = self.unsaved.lock().unwrap();
        let Some((_, hash)) = unsaved.iter().find(|(known, _)| known == token) else { return false };
        // a password change ends these too, even from another process
        self.store.secret(PASSWORD).is_ok_and(|now| now.as_ref() == Some(hash))
    }

    pub fn log_out(&self, token: &str) -> Result<()> {
        let token = digest(token);
        let mut unsaved = self.unsaved.lock().unwrap();
        if let Some(place) = unsaved.iter().position(|(known, _)| *known == token) {
            unsaved.swap_remove(place);
            return Ok(());
        }
        self.store.remove_session(&token)
    }

    /// per visitor, otherwise a stranger could lock the owner out
    fn count_try(&self, from: IpAddr) -> std::result::Result<(), Refused> {
        let mut tries = self.tries.lock().unwrap();
        while tries.front().is_some_and(|(at, _)| at.elapsed() > Duration::from_secs(60)) {
            tries.pop_front();
        }
        if tries.iter().filter(|(_, who)| *who == from).count() >= TRIES_PER_MINUTE {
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
        let code = auth.new_code().unwrap();
        auth.set_up(&code, "correct horse", HOME).await.unwrap();
        let hash = auth.store.secret(PASSWORD).unwrap().unwrap();
        assert!(hash.starts_with("$argon2id$v=19$m=7168,t=5,p=1$"), "{hash}");
        assert_eq!(auth.store.secret(CODE).unwrap(), None, "a code works once");
    }

    #[tokio::test]
    async fn one_hash_at_a_time() {
        let (_dir, auth) = auth();
        let code = auth.new_code().unwrap();
        auth.set_up(&code, "correct horse", HOME).await.unwrap();
        let busy = auth.hashing.lock().await;
        let mut login = std::pin::pin!(auth.log_in("correct horse", HOME));
        assert!(tokio::time::timeout(std::time::Duration::from_millis(300), &mut login).await.is_err());
        drop(busy);
        assert!(login.await.is_ok());
    }

    #[tokio::test]
    async fn a_login_that_cannot_be_saved_ends_with_the_password() {
        let (dir, auth) = auth();
        auth.set_up(&auth.new_code().unwrap(), "correct horse", HOME).await.unwrap();
        let db = rusqlite::Connection::open(dir.path().join("blups.db")).unwrap();
        db.execute_batch("DROP TABLE sessions").unwrap();
        let token = auth.log_in("correct horse", HOME).await.unwrap();
        assert!(auth.knows(&token) && !auth.knows("made up"));
        // reset-password runs in another process
        auth.store.set_secret(PASSWORD, None).unwrap();
        assert!(!auth.knows(&token));

        auth.set_up(&auth.new_code().unwrap(), "another one", HOME).await.unwrap();
        let token = auth.log_in("another one", HOME).await.unwrap();
        auth.log_out(&token).unwrap();
        assert!(!auth.knows(&token));
    }

    #[test]
    fn tokens_are_stored_as_hashes() {
        let (_dir, auth) = auth();
        let token = auth.new_session().unwrap();
        assert_eq!(token.len(), 64);
        assert!(auth.knows(&token));
        assert!(!auth.store.has_session(token.as_bytes(), now()).unwrap());
        assert!(!auth.knows(&auth.new_session().unwrap()[1..]));
    }
}
