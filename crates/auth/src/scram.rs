//! Server-side SCRAM-SHA-256 (RFC 5802 and RFC 7677). Sign the client's exact bytes.

use super::{base64, equal, hmac, random, sha256, Keys, Login, Verifier};

#[derive(Debug, PartialEq)]
pub struct AuthError {
    pub code: &'static str,
    pub message: &'static str,
}

const MALFORMED: AuthError = AuthError { code: "08P01", message: "malformed SCRAM message" };
const INTERNAL: AuthError = AuthError { code: "XX000", message: "could not generate SCRAM challenge" };

/// Each attribute occurs at most once. Optional extensions are signed but ignored.
fn extensions(text: &str, reserved: &str) -> bool {
    let mut seen = reserved.to_string();
    for field in text.split(',') {
        let mut chars = field.chars();
        let name = match chars.next() {
            Some(c) if c.is_ascii_alphabetic() && !seen.contains(c) => c,
            _ => return false,
        };
        if chars.next() != Some('=') || field.len() < 3 || field.contains('\0') {
            return false;
        }
        seen.push(name);
    }
    true
}

fn valid_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    while let Some(c) = bytes.next() {
        if c == 0 || (c == b'=' && !matches!((bytes.next(), bytes.next()), (Some(b'2'), Some(b'C')) | (Some(b'3'), Some(b'D')))) {
            return false;
        }
    }
    true
}

/// PostgreSQL authenticates the startup user. libpq sends an empty SASL name.
fn first(text: &str) -> Result<(&str, &str, &str), AuthError> {
    let (binding, bare) = if let Some(bare) = text.strip_prefix("n,,") {
        ("biws", bare)
    } else if let Some(bare) = text.strip_prefix("y,,") {
        ("eSws", bare)
    } else if text.starts_with("p=") {
        return Err(AuthError { code: "08P01", message: "SCRAM channel binding not supported" });
    } else {
        return Err(MALFORMED);
    };
    let (name, rest) = bare.strip_prefix("n=").and_then(|s| s.split_once(',')).ok_or(MALFORMED)?;
    let value = rest.strip_prefix("r=").ok_or(MALFORMED)?;
    let nonce = match value.split_once(',') {
        Some((nonce, extra)) if extensions(extra, "mnr") => nonce,
        Some(_) => return Err(MALFORMED),
        None => value,
    };
    if !valid_name(name) || nonce.is_empty() || !nonce.bytes().all(|b| b >= 33 && b <= 126) {
        return Err(MALFORMED);
    }
    Ok((binding, bare, nonce))
}

fn last<'a>(text: &'a str, binding: &str, nonce: &str) -> Result<(&'a str, Vec<u8>), AuthError> {
    let (signed, encoded) = text.split_once(",p=").ok_or(MALFORMED)?;
    let (channel, rest) = signed.strip_prefix("c=").and_then(|s| s.split_once(',')).ok_or(MALFORMED)?;
    let value = rest.strip_prefix("r=").ok_or(MALFORMED)?;
    let received = match value.split_once(',') {
        Some((received, extra)) if extensions(extra, "mcrp") => received,
        Some(_) => return Err(MALFORMED),
        None => value,
    };
    if channel != binding || received != nonce {
        return Err(MALFORMED);
    }
    match base64::decode(encoded) {
        Some(proof) if proof.len() == 32 => Ok((signed, proof)),
        _ => Err(MALFORMED),
    }
}

pub struct Exchange {
    binding: String,
    nonce: String,
    bare: String,
    pub challenge: String,
    keys: Keys,
    mock: bool,
}

impl Exchange {
    pub fn start(login: Login, text: &str) -> Result<Exchange, AuthError> {
        Self::bound(login,text,None,false)
    }

    /// Reject a GS2 downgrade indication when PLUS was advertised. Only
    /// the selected PLUS mechanism may use the endpoint binding.
    pub fn bound(login: Login, text: &str, endpoint: Option<&[u8]>, plus: bool) -> Result<Exchange,AuthError> {
        let mut random_bytes = [0u8; 18];
        random(&mut random_bytes).map_err(|_| INTERNAL)?;
        let suffix = base64::encode(&random_bytes);
        if plus {
            let header = "p=tls-server-end-point,,";
            let bare = text.strip_prefix(header).ok_or(MALFORMED)?;
            let mut channel = header.as_bytes().to_vec();
            channel.extend_from_slice(endpoint.ok_or(MALFORMED)?);
            let mut exchange = Self::with_nonce(login,&format!("n,,{}",bare),&suffix)?;
            exchange.binding = base64::encode(&channel);
            return Ok(exchange);
        }
        if endpoint.is_some() && text.starts_with("y,,") { return Err(MALFORMED); }
        Self::with_nonce(login,text,&suffix)
    }

    fn with_nonce(login: Login, text: &str, suffix: &str) -> Result<Exchange, AuthError> {
        let (binding, bare, client) = first(text)?;
        let keys = match login.verifier {
            Verifier::Scram(keys) => keys,
            _ => return Err(INTERNAL),
        };
        let nonce = format!("{}{}", client, suffix);
        let challenge = format!("r={},s={},i={}", nonce, base64::encode(&keys.salt), keys.iterations);
        Ok(Exchange {
            binding: binding.to_string(), nonce, bare: bare.to_string(), challenge, keys, mock: login.mock,
        })
    }

    /// Consume the challenge once. A well-formed invalid proof is a password failure.
    pub fn finish(self, text: &str) -> Result<Option<String>, AuthError> {
        let (signed, mut client_key) = last(text, &self.binding, &self.nonce)?;
        let transcript = format!("{},{},{}", self.bare, self.challenge, signed);
        let signature = hmac(&self.keys.stored, transcript.as_bytes());
        for (byte, mask) in client_key.iter_mut().zip(signature.iter()) {
            *byte ^= *mask;
        }
        if !equal(&sha256(&client_key), &self.keys.stored) || self.mock {
            return Ok(None);
        }
        let server = hmac(&self.keys.server, transcript.as_bytes());
        Ok(Some(format!("v={}", base64::encode(&server))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Users;

    fn example(user: &str) -> Exchange {
        let record = "user SCRAM-SHA-256$4096:W22ZaJ0SNY7soEsUEjb6gQ==$WG5d8oPm3OtcPnkdi4Uo7BkeZkBFzpcXkuLmtbsT4qY=:wfPLwcE6nTWhTAmQ7tl2KeoiWGPlZqQxSrmfPwDl2dU=";
        let users = match Users::parse("users", record) {
            Ok(users) => users,
            Err(_) => panic!("valid verifier"),
        };
        let login = Login::new(&users, user, b"seed", true);
        match Exchange::with_nonce(login, "n,,n=user,r=rOprNGfwEbeRWgbNEkqO", "%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0") {
            Ok(exchange) => exchange,
            Err(_) => panic!("valid first message"),
        }
    }

    #[test]
    fn rfc7677() {
        let exchange = example("user");
        assert!(exchange.challenge == "r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096");
        let text = "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ=";
        assert!(exchange.finish(text) == Ok(Some("v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=".to_string())));
        assert!(example("user").finish(&text.replace("dHz", "aHz")) == Ok(None));
        assert!(example("unknown").finish(text) == Ok(None));
        assert!(example("unknown").challenge == example("unknown").challenge);
    }

    #[test]
    fn client_first() {
        assert!(first("y,,n=,r=abc") == Ok(("eSws", "n=,r=abc", "abc")));
        assert!(first("n,,n=a=2Cb=3D,r=x,z=1").is_ok());
        for bad in ["", "p=tls-unique,,n=,r=x", "n,a=b,n=,r=x", "n,,r=x", "n,,n=x", "n,,n=,r=",
            "n,,n=,r=a b", "n,,n=,r=x,", "n,,n=,r=x,m=1", "n,,n=a=00,r=x", "n,,n=,r=x,r=x", "n,,n=,r=x\0"] {
            assert!(first(bad).is_err());
        }
    }

    #[test]
    fn client_final() {
        let good = "c=biws,r=x,p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ=";
        assert!(last(good, "biws", "x").is_ok());
        assert!(last(good, "eSws", "x").is_err());
        assert!(last(good, "biws", "y").is_err());
        for bad in ["", "c=biws,r=x", "c=biws,r=x,p=AA==", "c=biws,r=x,p=?", "r=x,c=biws,p="] {
            assert!(last(bad, "biws", "x").is_err());
        }
        assert!(last(&good.replace(",p=", ",r=x,p="), "biws", "x").is_err());
        assert!(last(&format!("{},z=1", good), "biws", "x").is_err());
    }
}
