//! Connection policy and the exchanges between StartupMessage and AuthenticationOk.

use std::io::{self, Read, Write};
use tls::Stream as TcpStream;
use std::time::{Duration, Instant};

use auth::{UserStore, Exchange, Hba, Login, Method, Users};
use wire::auth::{self as packet, Request};
use wire::WireError;

pub struct Policy {
    hba: Option<Hba>,
    users: Users,
    seed: Option<[u8; 32]>,
    pub timeout: Duration,
}

fn contents(path: &str) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|error| format!("{}: {}", path, error))
}

impl Policy {
    pub fn names(&self) -> std::collections::BTreeSet<String> { self.users.names() }

    pub fn file_user(&self,name:&str) -> bool { self.users.lookup(name).is_some() }

    /// A missing or unreadable configured file must never enable trust.
    fn read(hba: Option<&str>, users: Option<&str>) -> Result<(Option<Hba>, Users), String> {
        let hba = match hba {
            Some(path) => Some(Hba::parse(path, &contents(path)?)?),
            None => None,
        };
        let users = match users {
            Some(path) => Users::parse(path, &contents(path)?)?,
            None => Users::parse("", "")?,
        };
        Ok((hba, users))
    }

    /// The policy of the same files as they are now. It keeps the seed: a new
    /// one would change the salts shown for users that don't exist, and only
    /// those, which would tell them from real ones.
    pub fn again(&self, hba: Option<&str>, users: Option<&str>) -> Result<Policy, String> {
        let (hba, users) = Policy::read(hba, users)?;
        Ok(Policy { hba, users, seed: self.seed, timeout: self.timeout })
    }

    /// The first load, before bind.
    pub fn load(hba: Option<&str>, users: Option<&str>, seconds: u64) -> Result<Policy, String> {
        let (hba, users) = Policy::read(hba, users)?;
        if hba.is_none() {
            eprintln!("rattled: WARNING: no --hba supplied, trusting every connection");
        }
        let seed = if hba.is_some() { auth::mock_seed().ok() } else { None };
        Ok(Policy { hba, users, seed, timeout: Duration::from_secs(seconds) })
    }
}

/// One budget for all startup packets, including time spent waiting for partial reads.
pub struct Deadline {
    start: Instant,
    timeout: Duration,
}

impl Deadline {
    pub fn new(timeout: Duration) -> io::Result<Deadline> {
        Ok(Deadline { start: Instant::try_now()?, timeout })
    }

    pub fn remaining(&self) -> io::Result<Duration> {
        let elapsed = Instant::try_now()?.duration_since(self.start);
        match self.timeout.checked_sub(elapsed) {
            Some(left) if !left.is_zero() => Ok(left),
            _ => Err(io::Error::from(io::ErrorKind::TimedOut)),
        }
    }

    pub fn read(&self, stream: &mut TcpStream, mut buffer: &mut [u8]) -> io::Result<()> {
        while !buffer.is_empty() {
            stream.set_read_timeout(Some(self.remaining()?))?;
            let n = stream.read(buffer)?;
            buffer = match buffer.get_mut(n..) {
                Some(rest) if n != 0 => rest,
                _ => return Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
            };
        }
        Ok(())
    }

    pub fn clear(&self, stream: &TcpStream) -> io::Result<()> {
        self.remaining()?;
        stream.set_read_timeout(None)?;
        stream.set_write_timeout(None)
    }
}

enum Failure {
    Connection(io::Error),
    Fatal(&'static str, String),
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Failure {
        Failure::Connection(error)
    }
}

impl From<WireError> for Failure {
    fn from(error: WireError) -> Failure {
        Failure::Fatal(error.code, error.message)
    }
}

impl From<auth::AuthError> for Failure {
    fn from(error: auth::AuthError) -> Failure {
        Failure::Fatal(error.code, error.message.to_string())
    }
}

fn random_error() -> Failure {
    Failure::Fatal("XX000", "could not generate authentication challenge".to_string())
}

struct Channel<'a> {
    stream: &'a mut TcpStream,
    deadline: &'a Deadline,
}

impl Channel<'_> {
    fn send(&mut self, message: Request<'_>) -> io::Result<()> {
        self.stream.set_write_timeout(Some(self.deadline.remaining()?))?;
        self.stream.write_all(&packet::request(message))
    }

    fn ask(&mut self, message: Request<'_>) -> Result<Vec<u8>, Failure> {
        self.send(message)?;
        let mut header = [0u8; 5];
        self.deadline.read(self.stream, &mut header)?;
        let mut body = vec![0u8; packet::response_length(header)?];
        self.deadline.read(self.stream, &mut body)?;
        Ok(body)
    }

    fn scram(&mut self, login: Login) -> Result<bool, Failure> {
        let advertised = self.stream.endpoint.is_some();
        let initial = self.ask(if advertised { Request::SaslPlus } else { Request::Sasl })?;
        let (plus,first) = packet::initial(&initial,advertised)?;
        let first = match first {
            Some(text) => text,
            None => packet::sasl_response(&self.ask(Request::Continue(""))?)?,
        };
        let exchange = Exchange::bound(login, &first, self.stream.endpoint.as_deref(),plus)?;
        let response = self.ask(Request::Continue(&exchange.challenge))?;
        let text = packet::sasl_response(&response)?;
        match exchange.finish(&text)? {
            Some(signature) => {
                self.send(Request::Final(&signature))?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    fn check(&mut self, policy: &Policy, user: &str, database: &str, replication: bool, role: &engine::Admission) -> Result<bool, Failure> {
        let hba = match &policy.hba {
            None => return Ok(true),
            Some(hba) => hba,
        };
        let peer = self.stream.peer_addr()?.ip();
        let selected=hba.transport(peer,user,database,replication,&role.groups,self.stream.encrypted);
        // Both spellings reach OID 10. A broad fallback rule for postgres
        // must never weaken a specific rule for rattledb.
        if user=="postgres" && selected!=hba.transport(peer,"rattledb",database,replication,&role.groups,self.stream.encrypted) {
            return Err(Failure::Fatal("28000","inconsistent HBA methods for bootstrap alias".to_string()));
        }
        let method = match selected {
            Some(Method::Trust) => return Ok(true),
            denied @ (None | Some(Method::Reject)) => {
                let reason = if denied.is_none() { "no pg_hba.conf entry" } else { "pg_hba.conf rejects connection" };
                return Err(Failure::Fatal("28000", format!(
                    "{} for host \"{}\", user \"{}\", database \"{}\", {}", reason, peer, user, database, if self.stream.encrypted { "SSL encryption" } else { "no encryption" })));
            }
            Some(method) => method,
        };
        let seed = policy.seed.as_ref().ok_or_else(random_error)?;
        let verifier = if role.expired { None } else {
            let canonical=if user=="postgres" { "rattledb" } else { user };
            policy.users.lookup(canonical).or(policy.users.lookup(user)).or(role.verifier.as_ref())
        };
        let login = Login::from_verifier(verifier,user,seed,method==Method::Scram);
        if method == Method::Password {
            let body = self.ask(Request::Cleartext)?;
            return Ok(login.check_password(user, packet::password(&body)?));
        }
        // PostgreSQL upgrades an md5 rule to SCRAM when the role has a SCRAM secret.
        if method == Method::Md5 && login.uses_md5() {
            let salt = auth::md5_salt().map_err(|_| random_error())?;
            let body = self.ask(Request::Md5(salt))?;
            return Ok(login.check_md5(&salt, packet::password(&body)?));
        }
        self.scram(login)
    }
}

/// A sent FATAL is still a failed login. Only an explicit success reaches welcome().
pub fn authenticate(stream: &mut TcpStream, deadline: &Deadline, policy: &Policy, user: &str, database: &str, replication: bool, role: &engine::Admission)
    -> io::Result<bool>
{
    let mut channel = Channel { stream, deadline };
    match channel.check(policy, user, database, replication,role) {
        Ok(true) => return Ok(true),
        Ok(false) => super::fatal(stream, "28P01", &format!("password authentication failed for user \"{}\"", user))?,
        Err(Failure::Fatal(code, text)) => super::fatal(stream, code, &text)?,
        Err(Failure::Connection(error)) => return Err(error),
    }
    Ok(false)
}
