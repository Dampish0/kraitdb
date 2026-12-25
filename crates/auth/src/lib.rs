//! PostgreSQL login policy and password verification, independent of the SQL catalog.

mod base64;
mod client;
pub use client::{Client, Reply};
mod scram;
mod hba;
pub use hba::{describe, Hba, Method, Shown};

use std::collections::BTreeMap;
use std::io;
use crypto::{equal, hmac, md5, pbkdf2, random, sha256};
pub use scram::{AuthError, Exchange};

const ITERATIONS: u32 = 4096;

/// A catalog can provide the same lookup without exposing how it stores roles.
pub trait UserStore {
    fn lookup(&self, user: &str) -> Option<&Verifier>;
}

pub struct Users(BTreeMap<String, Verifier>);

impl UserStore for Users {
    fn lookup(&self, user: &str) -> Option<&Verifier> {
        self.0.get(user)
    }
}

impl Users {
    /// Startup reserves identities without exposing verifier contents.
    pub fn names(&self) -> std::collections::BTreeSet<String> { self.0.keys().cloned().collect() }

    /// Reject ambiguous records at startup. Never include a verifier in a diagnostic.
    pub fn parse(file: &str, text: &str) -> Result<Users, String> {
        let mut users = BTreeMap::new();
        for (index, line) in text.lines().enumerate() {
            let mut fields = line.split_whitespace();
            let user = match fields.next() {
                Some(user) if !user.starts_with('#') => user,
                _ => continue,
            };
            let number = index.saturating_add(1);
            let verifier = fields.next().and_then(Verifier::parse);
            match verifier {
                Some(value) if valid_user(user) && fields.next().is_none() => {
                    if users.insert(user.to_string(), value).is_some() {
                        return Err(format!("{}:{}: duplicate user", file, number));
                    }
                }
                _ => return Err(format!("{}:{}: expected username and password verifier", file, number)),
            }
        }
        Ok(Users(users))
    }
}

fn valid_user(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('#') && !name.chars().any(|c| c.is_whitespace() || c.is_control())
}

pub enum Verifier {
    Md5(String),
    Scram(Keys),
}

#[derive(Clone)]
pub struct Keys {
    iterations: u32,
    salt: Vec<u8>,
    stored: Vec<u8>,
    server: Vec<u8>,
}

impl Keys {
    /// Printable ASCII is unchanged by SASLprep. Use the original bytes for other input.
    fn derive(password: &[u8], salt: &[u8], iterations: u32) -> Keys {
        let salted = pbkdf2(password, salt, iterations);
        Keys {
            iterations,
            salt: salt.to_vec(),
            stored: sha256(&hmac(&salted, b"Client Key")),
            server: hmac(&salted, b"Server Key"),
        }
    }

    fn text(&self) -> String {
        format!("SCRAM-SHA-256${}:{}${}:{}", self.iterations, base64::encode(&self.salt),
            base64::encode(&self.stored), base64::encode(&self.server))
    }
}

impl Verifier {
    /// Parse PostgreSQL's rolpassword. Cap the work requested by an imported verifier.
    pub fn parse(text: &str) -> Option<Verifier> {
        if let Some(hex) = text.strip_prefix("md5") {
            if hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
                return Some(Verifier::Md5(hex.to_string()));
            }
            return None;
        }
        let (params, keys) = text.strip_prefix("SCRAM-SHA-256$")?.split_once('$')?;
        let (count, encoded) = params.split_once(':')?;
        let (stored, server) = keys.split_once(':')?;
        let iterations = count.parse::<u32>().ok()?;
        if !count.bytes().all(|b| b.is_ascii_digit()) || iterations == 0 || iterations > 1000000 || encoded.len() > 1024 {
            return None;
        }
        let salt = base64::decode(encoded)?;
        let stored = base64::decode(stored)?;
        let server = base64::decode(server)?;
        if salt.is_empty() || stored.len() != 32 || server.len() != 32 {
            return None;
        }
        Some(Verifier::Scram(Keys { iterations, salt, stored, server }))
    }
}

/// Emit a complete users-file record, so shell redirection never handles the password.
pub fn make_verifier(user: &str, password: &[u8]) -> Result<String, String> {
    if !valid_user(user) || password.is_empty() || password.contains(&0) {
        return Err("invalid username or password".to_string());
    }
    Ok(format!("{} {}", user, sql_password(password)?))
}

/// SQL role names may contain whitespace, so return just the verifier.
pub fn sql_password(password: &[u8]) -> Result<String,String> {
    let mut salt = [0u8; 16];
    random(&mut salt).map_err(|_| "could not generate random salt".to_string())?;
    Ok(Keys::derive(password, &salt, ITERATIONS).text())
}

/// Hold mock credentials for absent roles. Keep the salt stable across connections
/// to the same server and always disallow success, even for a matching mock proof.
pub struct Login {
    verifier: Verifier,
    mock: bool,
}

impl Login {
    pub fn new<S: UserStore>(store: &S, user: &str, seed: &[u8], require_scram: bool) -> Login {
        Self::from_verifier(store.lookup(user),user,seed,require_scram)
    }

    pub fn from_verifier(value: Option<&Verifier>, user: &str, seed: &[u8], require_scram: bool) -> Login {
        let verifier = match value {
            Some(Verifier::Md5(hex)) if !require_scram => Verifier::Md5(hex.clone()),
            Some(Verifier::Scram(keys)) => Verifier::Scram(keys.clone()),
            _ => {
                let mut salt = hmac(seed, user.as_bytes());
                salt.truncate(16);
                let keys = Keys { iterations: ITERATIONS, salt, stored: vec![0; 32], server: vec![0; 32] };
                return Login { verifier: Verifier::Scram(keys), mock: true };
            }
        };
        Login { verifier, mock: false }
    }

    pub fn uses_md5(&self) -> bool {
        matches!(&self.verifier, Verifier::Md5(_))
    }

    pub fn check_password(&self, user: &str, password: &[u8]) -> bool {
        let valid = match &self.verifier {
            Verifier::Md5(hex) => {
                let mut input = password.to_vec();
                input.extend_from_slice(user.as_bytes());
                equal(md5(&input).as_bytes(), hex.as_bytes())
            }
            Verifier::Scram(keys) => {
                let computed = Keys::derive(password, &keys.salt, keys.iterations);
                equal(&computed.server, &keys.server)
            }
        };
        valid && !self.mock && !password.is_empty()
    }

    pub fn check_md5(&self, salt: &[u8; 4], response: &[u8]) -> bool {
        match &self.verifier {
            Verifier::Md5(hex) => {
                let mut input = hex.as_bytes().to_vec();
                input.extend_from_slice(salt);
                equal(format!("md5{}", md5(&input)).as_bytes(), response) && !self.mock
            }
            _ => false,
        }
    }
}

pub fn md5_salt() -> io::Result<[u8; 4]> {
    let mut salt = [0u8; 4];
    random(&mut salt)?;
    Ok(salt)
}

pub fn mock_seed() -> io::Result<[u8; 32]> {
    let mut seed = [0u8; 32];
    random(&mut seed)?;
    Ok(seed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn users_and_verifier_types() {
        let record = "alice md54a0a68b43b6cd5cf266fa02f196e2371";
        let users = match Users::parse("users", record) {
            Ok(users) => users,
            Err(_) => panic!("valid MD5 record"),
        };
        let login = Login::new(&users, "alice", b"seed", false);
        assert!(login.uses_md5());
        assert!(login.check_password("alice", b"secret"));
        assert!(!login.check_password("alice", b"wrong"));
        assert!(Login::new(&users, "alice", b"seed", true).mock);
        assert!(Login::new(&users, "unknown", b"seed", false).mock);
        assert!(Users::parse("users", &format!("{}\n{}", record, record)).is_err());
        assert!(Users::parse("users", "\nuser plain").err().unwrap_or_default().starts_with("users:2:"));
    }

    #[test]
    fn verifier_format() {
        let salt = match base64::decode("W22ZaJ0SNY7soEsUEjb6gQ==") {
            Some(salt) => salt,
            None => panic!("valid salt"),
        };
        let text = Keys::derive(b"pencil", &salt, 4096).text();
        assert!(text == "SCRAM-SHA-256$4096:W22ZaJ0SNY7soEsUEjb6gQ==$WG5d8oPm3OtcPnkdi4Uo7BkeZkBFzpcXkuLmtbsT4qY=:wfPLwcE6nTWhTAmQ7tl2KeoiWGPlZqQxSrmfPwDl2dU=");
        assert!(Verifier::parse(&text).is_some());
        for bad in ["md5", "md5zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz", "SCRAM-SHA-256$1:YQ==$YQ==:YQ=="] {
            assert!(Verifier::parse(bad).is_none());
        }
        for count in ["0", "-1", "+1", "1000001", "999999999999999999"] {
            assert!(Verifier::parse(&text.replace("4096", count)).is_none());
        }
    }
}
