//! PostgreSQL authentication for the WAL receiver, base backup and CLI.
//! Only a completed certificate check permits a cleartext password request.
use super::{base64, equal, hmac, pbkdf2, random, sha256};
use crypto::wipe;

const BAD: &str = "invalid server authentication exchange";
const UNVERIFIED: &str = "refusing cleartext password without a verified server certificate; use sslmode=verify-full or pin";
const PLUS: &str = "SCRAM-SHA-256-PLUS";
const SCRAM: &str = "SCRAM-SHA-256";

type ResultOf<T> = Result<T,String>;

/// Own the entire PasswordMessage so the caller can send it directly and
/// a failed write also clears the buffer.
pub struct Reply(Vec<u8>);

impl Reply {
    pub fn bytes(&self) -> &[u8] { &self.0 }

    fn packet(body: &[u8], nul: bool) -> ResultOf<Self> {
        if body.len() > 8192 { return Err(BAD.to_string()); }
        let len = body.len() + 4 + if nul { 1 } else { 0 };
        let mut msg = Vec::with_capacity(len + 1);
        msg.push(b'p');
        msg.extend_from_slice(&(len as u32).to_be_bytes());
        msg.extend_from_slice(body);
        if nul { msg.push(0); }
        Ok(Self(msg))
    }
}

impl Drop for Reply {
    fn drop(&mut self) { wipe(&mut self.0); }
}

enum State {
    Start,
    Challenge(String,String),
    Signature(Vec<u8>),
    AwaitOk,
    Ready,
    Failed,
}

pub struct Client {
    variable: &'static str,
    verified: bool,
    endpoint: Option<Vec<u8>>,
    state: State,
}

impl Client {
    pub fn new(variable: &'static str, verified: bool, endpoint: Option<&[u8]>) -> Self {
        Self { variable,verified,endpoint:endpoint.map(|v| v.to_vec()),state:State::Start }
    }

    pub fn authenticated(&self) -> bool { matches!(self.state,State::Ready) }

    fn password(&self) -> ResultOf<Vec<u8>> {
        std::env::var(self.variable).ok().filter(|s| !s.is_empty()).map(|s| s.into_bytes())
            .ok_or_else(|| format!("missing {}",self.variable))
    }

    /// Consume every challenge once. In particular, AuthenticationOk cannot
    /// skip verification of the server proof or start another exchange.
    pub fn request(&mut self, body: &[u8]) -> ResultOf<Option<Reply>> {
        let state = std::mem::replace(&mut self.state,State::Failed);
        if body.len() > 8192 { return Err(BAD.to_string()); }
        match (state,body) {
            (State::Start | State::AwaitOk,[0,0,0,0]) => self.state = State::Ready,
            (State::Start,[0,0,0,3]) => {
                if !self.verified { return Err(UNVERIFIED.to_string()); }
                let mut password = self.password()?;
                let packet = Reply::packet(&password,true);
                wipe(&mut password);
                let reply = packet?;
                self.state = State::AwaitOk;
                return Ok(Some(reply));
            }
            (State::Start,[0,0,0,10,mechanisms @ ..]) => {
                let (method,header,binding) = select(mechanisms,self.endpoint.as_deref())?;
                let mut bytes = [0;18];
                random(&mut bytes).map_err(|_| "could not generate SCRAM nonce".to_string())?;
                let nonce = base64::encode(&bytes);
                let first = format!("{}n=,r={}",header,nonce);
                let mut msg = method.as_bytes().to_vec();
                msg.push(0);
                msg.extend_from_slice(&(first.len() as u32).to_be_bytes());
                msg.extend_from_slice(first.as_bytes());
                let reply = Reply::packet(&msg,false)?;
                self.state = State::Challenge(nonce,binding);
                return Ok(Some(reply));
            }
            (State::Challenge(nonce,binding),[0,0,0,11,data @ ..]) => {
                let challenge = std::str::from_utf8(data).map_err(|_| BAD.to_string())?;
                let mut password = self.password()?;
                let proof = respond(&nonce,&binding,challenge,&password);
                wipe(&mut password);
                let (reply,expected) = proof?;
                self.state = State::Signature(expected);
                return Ok(Some(reply));
            }
            (State::Signature(mut expected),[0,0,0,12,data @ ..]) => {
                let valid = std::str::from_utf8(data).ok().and_then(|v| v.strip_prefix("v="))
                    .and_then(base64::decode).map_or(false, |sig| equal(&expected,&sig));
                wipe(&mut expected);
                if !valid { return Err("SCRAM server signature verification failed".to_string()); }
                self.state = State::AwaitOk;
            }
            _ => return Err(BAD.to_string()),
        }
        Ok(None)
    }
}

/// Prefer PLUS regardless of offer order. With TLS but no PLUS offer,
/// the GS2 'y' flag lets a capable server detect a stripped offer.
fn select(data: &[u8], endpoint: Option<&[u8]>) -> ResultOf<(&'static str,&'static str,String)> {
    let list = std::str::from_utf8(data).ok().and_then(|s| s.strip_suffix("\0\0"))
        .ok_or_else(|| BAD.to_string())?;
    let mut plain = false;
    let mut plus = false;
    for name in list.split('\0') {
        if name.is_empty() { return Err(BAD.to_string()); }
        plain |= name == SCRAM;
        plus |= name == PLUS;
    }
    if let Some(digest) = endpoint {
        if plus {
            let header = "p=tls-server-end-point,,";
            let mut channel = header.as_bytes().to_vec();
            channel.extend_from_slice(digest);
            return Ok((PLUS,header,base64::encode(&channel)));
        }
        if plain { return Ok((SCRAM,"y,,","eSws".to_string())); }
    } else if plain && !plus {
        return Ok((SCRAM,"n,,","biws".to_string()));
    }
    Err("no suitable SCRAM mechanism".to_string())
}

fn respond(nonce: &str, binding: &str, challenge: &str, password: &[u8]) -> ResultOf<(Reply,Vec<u8>)> {
    let bad = || BAD.to_string();
    let mut fields = challenge.split(',');
    let combined = fields.next().and_then(|s| s.strip_prefix("r=")).ok_or_else(bad)?;
    let salt = fields.next().and_then(|s| s.strip_prefix("s=")).filter(|s| s.len() <= 1024)
        .and_then(base64::decode).ok_or_else(bad)?;
    let count = fields.next().and_then(|s| s.strip_prefix("i=")).ok_or_else(bad)?;
    let iterations = count.parse::<u32>().map_err(|_| bad())?;
    if fields.next().is_some() || !combined.starts_with(nonce) || combined.len() <= nonce.len()
        || !combined.bytes().all(|b| (33..=126).contains(&b)) || salt.is_empty()
        || !count.bytes().all(|b| b.is_ascii_digit()) || count.starts_with('0')
        || iterations < 4096 || iterations > 1000000 { return Err(bad()); }
    let final_bare = format!("c={},r={}",binding,combined);
    let transcript = format!("n=,r={},{},{}",nonce,challenge,final_bare);
    let mut salted = pbkdf2(password,&salt,iterations);
    let mut proof = hmac(&salted,b"Client Key");
    let mut server = hmac(&salted,b"Server Key");
    wipe(&mut salted);
    let mut stored = sha256(&proof);
    let mut signature = hmac(&stored,transcript.as_bytes());
    wipe(&mut stored);
    for (b,mask) in proof.iter_mut().zip(signature.iter()) { *b ^= *mask; }
    wipe(&mut signature);
    let expected = hmac(&server,transcript.as_bytes());
    wipe(&mut server);
    let mut body = format!("{},p={}",final_bare,base64::encode(&proof)).into_bytes();
    wipe(&mut proof);
    let reply = Reply::packet(&body,false);
    wipe(&mut body);
    Ok((reply?,expected))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_and_order() {
        for endpoint in [None,Some(b"binding".as_slice())] {
            let mut client = Client::new("RATTLEDB_REPL_PASSWORD",false,endpoint);
            assert!(client.request(&[0,0,0,3]).err().as_deref() == Some(UNVERIFIED));
            assert!(client.request(&[0,0,0,0]).is_err());
        }
        let mut client = Client::new("PGPASSWORD",true,None);
        client.state = State::Signature(vec![42;32]);
        assert!(client.request(&[0,0,0,0]).is_err());
        client.state = State::Signature(vec![42;32]);
        assert!(client.request(b"\0\0\0\x0cv=AA==").is_err());
        assert!(!client.authenticated());
    }

    #[test]
    fn challenge_and_binding() {
        let list = b"SCRAM-SHA-256\0SCRAM-SHA-256-PLUS\0\0";
        assert!(select(list,Some(b"hash")).map(|v| v.0) == Ok(PLUS));
        assert!(select(list,None).is_err());
        assert!(select(b"SCRAM-SHA-256\0\0",Some(b"hash")).map(|v| v.1) == Ok("y,,"));
        for bad in ["r=x,s=AA==,i=4096","r=y1,s=AA==,i=4096","r=x1,s=AA==,i=1000001",
            "r=x1,s=AA==,i=1","r=x1,s=AA==,i=4096,r=x","r=x1,s=!,i=4096"] {
            assert!(respond("x","biws",bad,b"test").is_err());
        }
    }
}
