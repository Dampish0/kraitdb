//! Host-based authentication. Parse all records before accepting connections.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Method {
    Trust,
    Reject,
    Password,
    Md5,
    Scram,
}

enum Address {
    Never,
    All,
    Network(IpAddr, u32),
}

impl Address {
    fn parse(text: &str) -> Option<Address> {
        if text == "all" {
            return Some(Address::All);
        }
        let (host, width) = text.split_once('/')?;
        let ip = host.parse::<IpAddr>().ok()?;
        let bits = width.parse::<u32>().ok()?;
        let max = if ip.is_ipv4() { 32 } else { 128 };
        if !width.bytes().all(|b| b.is_ascii_digit()) || bits > max {
            return None;
        }
        Some(Address::Network(ip, bits))
    }

    fn accepts(&self, peer: IpAddr) -> bool {
        match self {
            Address::Never => false,
            Address::All => true,
            Address::Network(net, bits) => match (*net, peer) {
                (IpAddr::V4(a), IpAddr::V4(b)) => (a.to_bits() ^ b.to_bits()).leading_zeros() >= *bits,
                (IpAddr::V6(a), IpAddr::V6(b)) => (a.to_bits() ^ b.to_bits()).leading_zeros() >= *bits,
                _ => false,
            },
        }
    }
}

struct Name {
    text: String,
    quoted: bool,
}

impl Name {
    fn accepts(&self, value: &str) -> bool {
        (!self.quoted && self.text == "all") || self.text == value
    }
}

type Field = Vec<Name>;

/// Keep commas inside quotes and preserve quoted keywords as literal names.
fn fields(line: &str) -> Result<Vec<Field>, &'static str> {
    let mut result = Vec::new();
    let mut list = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        while matches!(chars.peek(), Some(' ') | Some('\t')) {
            chars.next();
        }
        if matches!(chars.peek(), None | Some('#')) {
            if !list.is_empty() {
                return Err("missing name after comma");
            }
            return Ok(result);
        }
        let mut text = String::new();
        let mut quoted = false;
        let mut inside = false;
        while let Some(&c) = chars.peek() {
            if !inside && matches!(c, ' ' | '\t' | ',' | '#') {
                break;
            }
            chars.next();
            if c == '"' {
                quoted = true;
                if inside && chars.peek() == Some(&'"') {
                    chars.next();
                    text.push('"');
                } else {
                    inside = !inside;
                }
            } else {
                text.push(c);
            }
        }
        if inside || text.is_empty() || text.contains('\0') {
            return Err("empty or unterminated field");
        }
        if !quoted && (text.starts_with('@') || text.starts_with('/')) {
            return Err("unsupported name or address");
        }
        list.push(Name { text, quoted });
        while matches!(chars.peek(), Some(' ') | Some('\t')) {
            chars.next();
        }
        if chars.peek() == Some(&',') {
            chars.next();
        } else {
            result.push(std::mem::take(&mut list));
        }
    }
}

fn single(field: &Field) -> Result<&str, &'static str> {
    match field.first() {
        Some(name) if field.len() == 1 && !name.quoted => Ok(&name.text),
        _ => Err("expected one unquoted word"),
    }
}

struct Rule {
    databases: Field,
    users: Field,
    address: Address,
    tls: Option<bool>,
    method: Method,
}

fn rule(line: &str) -> Result<Option<Rule>, &'static str> {
    let mut parts = fields(line)?.into_iter();
    let kind = match parts.next() {
        Some(field) => field,
        None => return Ok(None),
    };
    let databases = parts.next().ok_or("missing database")?;
    let users = parts.next().ok_or("missing user")?;
    let transport = single(&kind)?;
    let tls = match transport { "hostssl" => Some(true), "hostnossl" => Some(false), _ => None };
    let address = match transport {
        "local" => Address::Never,
        "host" | "hostssl" | "hostnossl" => {
            let field = parts.next().ok_or("missing address")?;
            let net = Address::parse(single(&field)?).ok_or("invalid CIDR address")?;
            net
        }
        _ => return Err("invalid connection type"),
    };
    let method = match single(&parts.next().ok_or("missing method")?)? {
        "trust" => Method::Trust,
        "reject" => Method::Reject,
        "password" => Method::Password,
        "md5" => Method::Md5,
        "scram-sha-256" => Method::Scram,
        _ => return Err("invalid authentication method"),
    };
    if parts.next().is_some() {
        return Err("unexpected authentication option");
    }
    Ok(Some(Rule { databases, users, address, tls, method }))
}

pub struct Hba(Vec<Rule>);

/// The records of a file, each with its first physical line. A continuation
/// that the file ends in the middle of is an error.
fn records(text: &str) -> Vec<(usize, Result<String, &'static str>)> {
    let mut found = Vec::new();
    let mut lines = text.lines().enumerate();
    while let Some((index, line)) = lines.next() {
        let number = index.saturating_add(1);
        let mut record = String::new();
        let mut part = line;
        let mut complete = true;
        while let Some(prefix) = part.strip_suffix('\\') {
            record.push_str(prefix);
            part = match lines.next() {
                Some((_, next)) => next,
                None => { complete = false; "" }
            };
        }
        record.push_str(part);
        found.push((number, if complete { Ok(record) } else { Err("incomplete continuation") }));
    }
    found
}

/// A rule as pg_hba_file_rules shows it. No field holds a secret.
pub struct Shown {
    pub kind: &'static str,
    pub databases: Vec<String>,
    pub users: Vec<String>,
    pub address: Option<String>,
    pub netmask: Option<String>,
    pub method: &'static str,
}

impl Rule {
    fn shown(&self) -> Shown {
        let names = |field: &Field| field.iter().map(|n| n.text.clone()).collect();
        let (address, netmask) = match &self.address {
            Address::Never => (None, None),
            Address::All => (Some("all".to_string()), None),
            Address::Network(net, bits) => {
                let mask = match net {
                    IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::from_bits(
                        u32::MAX.checked_shl(32u32.saturating_sub(*bits)).unwrap_or(0))),
                    IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::from_bits(
                        u128::MAX.checked_shl(128u32.saturating_sub(*bits)).unwrap_or(0))),
                };
                (Some(net.to_string()), Some(mask.to_string()))
            }
        };
        let kind = match (&self.address, self.tls) {
            (Address::Never, _) => "local",
            (_, Some(true)) => "hostssl",
            (_, Some(false)) => "hostnossl",
            (_, None) => "host",
        };
        let method = match self.method {
            Method::Trust => "trust",
            Method::Reject => "reject",
            Method::Password => "password",
            Method::Md5 => "md5",
            Method::Scram => "scram-sha-256",
        };
        Shown { kind, databases: names(&self.databases), users: names(&self.users), address, netmask, method }
    }
}

/// Every record of a file with its line: the rule, or why it isn't one.
pub fn describe(text: &str) -> Vec<(usize, Result<Shown, &'static str>)> {
    records(text).into_iter().filter_map(|(number, record)| {
        match record.and_then(|r| rule(&r)) {
            Ok(None) => None,
            Ok(Some(item)) => Some((number, Ok(item.shown()))),
            Err(reason) => Some((number, Err(reason))),
        }
    }).collect()
}

impl Hba {
    /// A continued record is diagnosed at its first physical line.
    pub fn parse(file: &str, text: &str) -> Result<Hba, String> {
        let mut rules = Vec::new();
        for (number, record) in records(text) {
            match record.and_then(|r| rule(&r)) {
                Ok(Some(item)) => rules.push(item),
                Ok(None) => {}
                Err(reason) => return Err(format!("{}:{}: {}", file, number, reason)),
            }
        }
        Ok(Hba(rules))
    }

    /// No match is distinct from an explicit reject, and both deny access.
    pub fn method(&self, peer: IpAddr, user: &str, database: &str) -> Option<Method> {
        self.access(peer, user, database, false)
    }

    /// The unquoted replication selector is disjoint from ordinary
    /// databases, including all and a literal database named replication.
    pub fn access(&self, peer: IpAddr, user: &str, database: &str, replication: bool) -> Option<Method> {
        self.with_groups(peer,user,database,replication,&[])
    }

    pub fn with_groups(&self, peer: IpAddr, user: &str, database: &str, replication: bool, groups: &[String]) -> Option<Method> {
        self.transport(peer,user,database,replication,groups,false)
    }

    pub fn transport(&self, peer: IpAddr, user: &str, database: &str, replication: bool,
        groups: &[String], encrypted: bool) -> Option<Method> {
        for rule in &self.0 {
            if rule.tls.map_or(true,|tls| tls == encrypted) && rule.address.accepts(peer)
                && rule.users.iter().any(|name| {
                    if !name.quoted {
                        if let Some(group) = name.text.strip_prefix('+') { return groups.iter().any(|g| g == group); }
                    }
                    name.accepts(user)
                })
                && rule.databases.iter().any(|name| {
                    if !name.quoted && name.text == "replication" {
                        replication
                    } else if replication {
                        false
                    } else if !name.quoted && name.text == "sameuser" {
                        user == database
                    } else if !name.quoted && matches!(name.text.as_str(), "samerole" | "samegroup") {
                        // A role is a member of itself.
                        user == database || groups.iter().any(|g| g == database)
                    } else {
                        name.accepts(database)
                    }
                })
            {
                return Some(rule.method);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Hba {
        match Hba::parse("test", text) {
            Ok(hba) => hba,
            Err(_) => panic!("valid hba"),
        }
    }

    fn ip(text: &str) -> IpAddr {
        match text.parse() {
            Ok(addr) => addr,
            Err(_) => panic!("valid IP"),
        }
    }

    #[test]
    fn group_membership() {
        let rules=parse("host all +ops all scram-sha-256");
        let peer=ip("127.0.0.1");
        assert!(rules.with_groups(peer,"alice","db",false,&["ops".to_string()])==Some(Method::Scram));
        let same = parse("host samerole all 127.0.0.1/32 trust\nhost all all 127.0.0.1/32 reject\n");
        assert!(same.with_groups(peer,"alice","ops",false,&["ops".to_string()])==Some(Method::Trust));
        assert!(same.with_groups(peer,"alice","alice",false,&[])==Some(Method::Trust));
        assert!(same.with_groups(peer,"alice","other",false,&["ops".to_string()])==Some(Method::Reject));
        assert!(rules.method(peer,"+ops","db").is_none());
    }

    #[test]
    fn first_match() {
        let rules = parse("local all all reject\nhostssl all all all reject\n\
            hostnossl sameuser, demo alice,bob 10.1.2.0/25 scram-sha-256\n\
            host all all 0.0.0.0/0 md5\nhost all all all trust");
        assert!(rules.method(ip("10.1.2.127"), "bob", "demo") == Some(Method::Scram));
        assert!(rules.method(ip("10.1.2.0"), "alice", "alice") == Some(Method::Scram));
        assert!(rules.method(ip("10.1.2.128"), "bob", "demo") == Some(Method::Md5));
        assert!(rules.method(ip("10.1.2.0"), "bob", "sameuser") == Some(Method::Md5));
        assert!(rules.method(ip("10.1.2.0"), "other", "demo") == Some(Method::Md5));
        assert!(rules.method(ip("::1"), "bob", "demo") == Some(Method::Trust));
    }

    #[test]
    fn replication_is_separate() {
        let rules = parse("host all all all reject\nhost replication alice all trust");
        let peer = ip("::1");
        assert!(rules.access(peer, "alice", "db", true) == Some(Method::Trust));
        assert!(rules.access(peer, "bob", "db", true).is_none());
        assert!(rules.method(peer, "alice", "replication") == Some(Method::Reject));
        let quoted = parse("host \"replication\" alice all trust");
        assert!(quoted.access(peer, "alice", "replication", true).is_none());
        assert!(quoted.method(peer, "alice", "replication") == Some(Method::Trust));
    }

    #[test]
    fn ipv6() {
        let rules = parse("host all all ::1/128 password\nhost all all 2001:db8::/32 reject");
        assert!(rules.method(ip("::1"), "u", "d") == Some(Method::Password));
        assert!(rules.method(ip("2001:db8:1::4"), "u", "d") == Some(Method::Reject));
        assert!(rules.method(ip("2001:db9::1"), "u", "d").is_none());
        assert!(rules.method(ip("127.0.0.1"), "u", "d").is_none());
    }

    #[test]
    fn quoting_and_continuation() {
        let rules = parse("# comment\nhost \"all\",\"a,# b\" \"a\"\"b\",\\\n \"all\" all trust # trailing");
        let peer = ip("::1");
        assert!(rules.method(peer, "a\"b", "a,# b") == Some(Method::Trust));
        assert!(rules.method(peer, "all", "all") == Some(Method::Trust));
        assert!(rules.method(peer, "all", "any").is_none());
        assert!(rules.method(peer, "any", "all").is_none());
    }

    #[test]
    fn described_rules() {
        let shown = describe("# c\nlocal all all trust\nhost a,b +g 10.1.0.0/12 md5\nbad\nhostssl all all ::/0 reject");
        assert!(shown.len() == 4);
        let lines: Vec<usize> = shown.iter().map(|r| r.0).collect();
        assert!(lines == vec![2, 3, 4, 5]);
        let masks: Vec<String> = shown.iter().filter_map(|r| r.1.as_ref().ok().and_then(|s| s.netmask.clone())).collect();
        assert!(masks == vec!["255.240.0.0".to_string(), "::".to_string()]);
        assert!(shown.iter().filter(|r| r.1.is_err()).count() == 1);
    }

    #[test]
    fn errors_include_record_location() {
        for bad in ["host all all", "other all all all trust", "host all all ::/129 trust",
            "host all all 10.0.0.1/33 trust", "host all all localhost trust", "host all all all typo",
            "host all all all trust x", "local all all peer", "host \"all all all trust", "host all ,,a all trust",
            "host all all all trust\\", "hostssl all all bad trust"] {
            let result = Hba::parse("rules", &format!("# ok\n{}", bad));
            assert!(result.err().unwrap_or_default().starts_with("rules:2:"));
        }
    }
}
