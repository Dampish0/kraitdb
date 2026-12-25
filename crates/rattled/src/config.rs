//! What the server can load again while it runs: the TLS identity, the access
//! rules and the users file. SIGHUP and pg_reload_conf() both come here.
//! Flags are not part of it.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use super::login::Policy;
use super::Security;

pub struct Config {
    security: Arc<Security>,
    hba: Option<String>,
    users: Option<String>,
    /// Names whose role the server reserved when it started. Only a start can
    /// reserve another one, before any session could create that role itself.
    reserved: BTreeSet<String>,
    /// The policy of new connections, and when it was loaded.
    current: Mutex<(Arc<Policy>, i64)>,
}

impl Config {
    /// Load once, before bind. The TLS identity is already in `security`.
    pub fn load(security: Arc<Security>, hba: Option<String>, users: Option<String>, seconds: u64) -> Result<Config, String> {
        let policy = Policy::load(hba.as_deref(), users.as_deref(), seconds)?;
        let reserved = policy.names();
        let current = Mutex::new((Arc::new(policy), engine::micros().unwrap_or(0)));
        Ok(Config { security, hba, users, reserved, current })
    }

    fn current(&self) -> std::sync::MutexGuard<'_, (Arc<Policy>, i64)> {
        self.current.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The names that the users file gave at the start.
    pub fn names(&self) -> BTreeSet<String> { self.reserved.clone() }

    /// The policy for one connection, from its first byte to its login.
    pub fn policy(&self) -> Arc<Policy> { Arc::clone(&self.current().0) }

    /// The path given to --hba.
    pub fn access_rules(&self) -> Option<String> { self.hba.clone() }

    /// When the files were last loaded, in microseconds since 2000.
    pub fn loaded(&self) -> i64 { self.current().1 }

    fn next_policy(&self) -> Result<Policy, String> {
        let next = self.policy().again(self.hba.as_deref(), self.users.as_deref())?;
        match next.names().difference(&self.reserved).next() {
            Some(name) => Err(format!("user \"{}\" is new in the users file; restart the server to add it", name)),
            None => Ok(next),
        }
    }

    /// Load everything again. What can't be loaded stays as it is, with the
    /// reason in the log. Returns whether all of it was loaded.
    pub fn reload(&self) -> bool {
        let mut done = true;
        if let Err(e) = self.security.reload() {
            eprintln!("rattled: retaining previous TLS identity: {}", e);
            done = false;
        }
        match self.next_policy() {
            Ok(next) => *self.current() = (Arc::new(next), engine::micros().unwrap_or(0)),
            Err(e) => {
                eprintln!("rattled: retaining previous access rules and users: {}", e);
                done = false;
            }
        }
        if done { eprintln!("rattled: configuration files loaded again"); }
        done
    }
}
