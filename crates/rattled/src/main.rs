//! rattled, the rattleDB server. Each connection owns a session and shares one durable store.

mod activity;
mod notify;
mod admission;
mod batch;
mod spaces;
mod session;
mod encoding;
mod protocol;
mod copy;
mod login;
mod config;
mod slots;
mod analyzing;
mod autovacuum;

use std::io::{self, Read, Write};
use std::net::TcpListener;
use tls::Stream as TcpStream;

/// Load and validate both files before taking the publication lock.
struct Security {
    files: Option<(String,String)>,
    ciphers: String,
    proxy: Option<tls::Proxy>,
    current: Mutex<Option<Arc<tls::Identity>>>,
}

impl Security {
    fn reload(&self) -> Result<(),String> {
        if let Some((cert,key)) = &self.files {
            let next = tls::Identity::load(cert,key,&self.ciphers)?;
            *self.current.lock().map_err(|_| "TLS lock failed".to_string())? = Some(Arc::new(next));
        }
        Ok(())
    }
}
use std::signal::{Signal, Signals};
use std::sync::{Arc, Mutex};
use spaces::Shared;
use std::thread;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

use activity::Registry;
use slots::Slots;
use repl::Sessions;

use engine::Engine;
use types::SqlError;
use wire::Startup;

const DEFAULT_LISTEN: &str = "127.0.0.1:5432";
const OUTPUT_LIMIT: usize = 64 * 1024;
/// Enough to read the startup packets and to run TLS and SCRAM. A session
/// gets its large stack only once it has logged in.
const LOGIN_STACK: usize = 2 * 1024 * 1024;

fn usage() -> ! {
    eprintln!("usage: rattled --data DIR [--buffers N] [--listen ADDRESS:PORT] [--hba FILE] [--users FILE] [--authentication-timeout SECONDS] [--max-prepared-transactions N]");
    eprintln!("       [--max-connections N] [--autovacuum on|off]");
    eprintln!("       [--tls-cert FILE --tls-key FILE] [--ssl on|off] [--ssl-min-protocol-version TLSv1.3] [--ssl-ciphers LIST]");
    eprintln!("       [--proxy-protocol-from CIDR[,CIDR]]");
    eprintln!("       [--standby-of HOST:PORT] [--slot NAME] [--replication-user USER] [--sync-standbys N] [--max-slot-wal-keep MB]");
    eprintln!("       [--wal-archive DIR] [--restore-from DIR --recovery-target latest|lsn=X/Y|time=STAMP|name=LABEL|xid=N]");
    eprintln!("       [--recovery-inclusive on|off] [--recovery-action pause|promote|shutdown] [--timezone-dir DIR]");
    eprintln!("       rattled basebackup --from HOST:PORT --data DIR");
    eprintln!("       rattled --make-verifier USER");
    std::process::exit(2);
}

fn make_verifier(user: &str) -> Result<String, String> {
    let mut password = Vec::new();
    let limit = wire::auth::MAX_PASSWORD_LENGTH;
    let mut input = io::stdin().take(limit.saturating_add(2) as u64);
    io::BufRead::read_until(&mut io::BufReader::new(&mut input), b'\n', &mut password)
        .map_err(|_| "could not read password".to_string())?;
    if password.last() == Some(&b'\n') {
        password.pop();
        if password.last() == Some(&b'\r') {
            password.pop();
        }
    }
    if password.len() >= limit {
        return Err("password too long".to_string());
    }
    auth::make_verifier(user, &password)
}

fn main() {
    let mut args = std::env::args().skip(1).peekable();
    let backup = args.peek().map_or(false, |s| s == "basebackup");
    if backup { args.next(); }
    let mut source = None;
    let mut archive = None;
    let mut restore = None;
    let mut target = None;
    let mut inclusive = None;
    let mut action = None;
    let mut standby = None;
    let mut slot = None;
    let mut replication_user = None;
    let mut required = None;
    let mut cap = None;
    let mut data = None;
    let mut frames = None;
    let mut listen = None;
    let mut prepared = None;
    let mut hba = None;
    let mut users = None;
    let mut timeout = None;
    let mut cert = None;
    let mut key = None;
    let mut ssl = None;
    let mut proxy = None;
    let mut ciphers = tls::CIPHERS.to_string();
    let mut zones = None;
    let mut connections = None;
    let mut autovacuum_on = None;
    while let Some(flag) = args.next() {
        let value = match args.next() {
            Some(value) => value,
            None => usage(),
        };
        match flag.as_str() {
            "--tls-cert" if cert.is_none() => cert = Some(value),
            "--tls-key" if key.is_none() => key = Some(value),
            "--ssl" if ssl.is_none() => ssl = Some(match value.as_str() { "on" => true, "off" => false, _ => usage() }),
            "--ssl-min-protocol-version" if value == "TLSv1.3" => {}
            "--ssl-ciphers" => ciphers = value,
            "--proxy-protocol-from" if proxy.is_none() => proxy = Some(tls::Proxy::parse(&value).unwrap_or_else(|| usage())),
            "--data" if data.is_none() && !value.is_empty() => data = Some(value),
            "--buffers" if frames.is_none() => match value.parse::<usize>() {
                Ok(n) if n >= 2 && n <= 1048576 => frames = Some(n),
                _ => usage(),
            },
            "--from" if backup && source.is_none() => source = Some(value),
            "--wal-archive" if archive.is_none() && !value.is_empty() => archive = Some(value),
            "--restore-from" if restore.is_none() && !value.is_empty() => restore = Some(value),
            "--recovery-target" if target.is_none() => target = Some(value),
            "--recovery-inclusive" if inclusive.is_none() => inclusive = Some(match value.as_str() {
                "true" | "on" => true, "false" | "off" => false, _ => usage(),
            }),
            "--recovery-action" if action.is_none() && matches!(value.as_str(), "pause" | "shutdown" | "promote") => action = Some(value),
            "--standby-of" if standby.is_none() => standby = Some(value),
            "--slot" if slot.is_none() => slot = Some(value),
            "--replication-user" if replication_user.is_none() && !value.is_empty() => replication_user = Some(value),
            "--sync-standbys" if required.is_none() => match value.parse::<usize>() {
                Ok(n) => required = Some(n),
                Err(_) => usage(),
            },
            "--max-slot-wal-keep" if cap.is_none() => match value.parse::<u64>().ok().and_then(|n| n.checked_mul(1048576)) {
                Some(n) => cap = Some(n),
                None => usage(),
            },
            "--listen" if listen.is_none() => listen = Some(value),
            "--max-prepared-transactions" if prepared.is_none() => match value.parse::<u32>() {
                Ok(n) if n <= 262143 => prepared = Some(n),
                _ => usage(),
            },
            "--max-connections" if connections.is_none() => match value.parse::<u32>() {
                Ok(n) if n >= 1 && n <= 262143 => connections = Some(n as usize),
                _ => usage(),
            },
            "--autovacuum" if autovacuum_on.is_none() => autovacuum_on = Some(match value.as_str() {
                "on" => true, "off" => false, _ => usage(),
            }),
            "--timezone-dir" if zones.is_none() && !value.is_empty() => zones = Some(value),
            "--hba" if hba.is_none() => hba = Some(value),
            "--users" if users.is_none() => users = Some(value),
            "--authentication-timeout" if timeout.is_none() => match value.parse::<u64>() {
                Ok(n) if n > 0 && n <= 600 => timeout = Some(n),
                _ => usage(),
            },
            "--make-verifier" if data.is_none() && frames.is_none() && listen.is_none() && hba.is_none() && users.is_none()
                && timeout.is_none() && args.next().is_none() => {
                match make_verifier(&value) {
                    Ok(record) => println!("{}", record),
                    Err(error) => {
                        eprintln!("rattled: {}", error);
                        std::process::exit(1);
                    }
                }
                return;
            }
            _ => usage(),
        }
    }
    let dir = match data { Some(dir) => dir, None => usage() };
    if let Some(zones) = zones { types::set_zone_directory(&zones); }
    if restore.is_none() && (target.is_some() || inclusive.is_some() || action.is_some())
        || restore.is_some() && (standby.is_some() || archive.is_some())
        || archive.is_some() && standby.is_some() || backup && (restore.is_some() || archive.is_some()) { usage(); }
    let recovery = restore.map(|dir| repl::Recovery { dir,
        target: target.unwrap_or_else(|| "latest".to_string()), inclusive: inclusive.unwrap_or(true),
        action: action.unwrap_or_else(|| "pause".to_string()) });
    if backup {
        let address = match source { Some(s) => s, None => usage() };
        if let Err(e) = repl::basebackup(&address, &dir) {
            eprintln!("rattled: base backup failed: {} {}", e.code, e.message);
            std::process::exit(1);
        }
        return;
    }
    let files = match (cert,key) {
        (Some(c),Some(k)) if ssl != Some(false) => Some((c,k)),
        (None,None) if ssl != Some(true) && ciphers == tls::CIPHERS => None,
        _ => usage(),
    };
    let security = Arc::new(Security { files,ciphers,proxy,current:Mutex::new(None) });
    if let Err(e) = security.reload() {
        eprintln!("rattled: {}",e);
        std::process::exit(1);
    }
    if slot.is_some() && standby.is_none() { usage(); }
    let connections = connections.unwrap_or(100);
    if connections <= slots::RESERVED {
        eprintln!("rattled: superuser_reserved_connections ({}) plus reserved_connections (0) must be less than max_connections ({})",
            slots::RESERVED, connections);
        std::process::exit(1);
    }
    let autovacuum_on = autovacuum_on.unwrap_or(true);
    // Seconds; for tests, which can't wait a minute.
    let naptime = std::env::var("RATTLEDB_AUTOVACUUM_NAPTIME").ok().and_then(|v| v.parse::<u32>().ok())
        .filter(|n| *n >= 1 && *n <= 2_147_483).unwrap_or(60);
    let mut options = store::Options::default();
    // 128 MB, like PostgreSQL and as SHOW shared_buffers says.
    options.frames = frames.unwrap_or(16384);
    let listen = listen.unwrap_or_else(|| String::from(DEFAULT_LISTEN));
    let config = match config::Config::load(Arc::clone(&security), hba, users, timeout.unwrap_or(60)) {
        Ok(config) => Arc::new(config),
        Err(error) => {
            eprintln!("rattled: {}", error);
            std::process::exit(1);
        }
    };
    // Rattle blocks subscribed signals before any worker inherits the mask.
    let signals = match Signals::new(&[Signal::Terminate, Signal::Interrupt, Signal::Hangup, Signal::User1]) {
        Ok(signals) => signals,
        Err(e) => {
            eprintln!("rattled: cannot subscribe to signals: {}", e);
            std::process::exit(1);
        }
    };
    let sessions = Arc::new(Registry::default());
    sessions.configure(&config);
    let opened = repl::Node::open(&dir, options, standby.is_some() || recovery.is_some(), required.unwrap_or(0), cap, archive.as_deref(), sessions.clone())
        .and_then(|(node, store)| {
            if let Some(request) = &recovery {
                node.recover(&store, request)?;
                if request.action == "shutdown" { store.close()?; std::process::exit(0); }
            }
            let node = Arc::new(node);
            let mut names=config.names();
            if let Some(name)=&replication_user { names.insert(name.clone()); }
            let mut engine = Engine::with_logins(store, Some(node.clone()),names)?;
            engine.session_stack();
            if !node.standby() { node.publish(engine.store()?)?; }
            Shared::new(engine, &dir, node, replication_user, sessions.clone())
        });
    let engine = match opened {
        Ok(shared) => Arc::new(shared),
        Err(e) => {
            eprintln!("rattled: cannot open {}: {} {}", dir, e.code, e.message);
            std::process::exit(1);
        }
    };
    let reload = Arc::clone(&config);
    let shutdown = Arc::clone(&engine);
    if let Err(e) = thread::Builder::new().spawn(move || {
        loop {
            match signals.wait() {
                Ok(Signal::Hangup) => {
                    reload.reload();
                }
                Ok(Signal::User1) => {
                    if let Err(e) = shutdown.promote() { eprintln!("rattled: promotion failed: {}", e.message); }
                }
                Ok(_) => break,
                Err(e) => { eprintln!("rattled: signal wait failed: {}", e); break; }
            }
        }
        match shutdown.close() {
            Ok(()) => {
                eprintln!("rattled: clean shutdown");
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("rattled: shutdown failed: {}", e.message);
                std::process::exit(1);
            }
        }
    }) {
        eprintln!("rattled: cannot start signal waiter: {}", e);
        std::process::exit(1);
    }
    let listener = match TcpListener::bind(listen.as_str()) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("rattled: can't listen on {}: {}", listen, error);
            std::process::exit(1);
        }
    };
    if let Some(dest) = archive {
        let node = engine.node.clone();
        if let Err(e) = thread::Builder::new().spawn(move || node.archive(&dest)) {
            eprintln!("rattled: cannot start archiver: {}", e);
            std::process::exit(1);
        }
    }
    if let Some(address) = standby {
        let host = engine.clone();
        if let Err(e) = thread::Builder::new().stack_size(8 * 1024 * 1024).spawn(move || {
            repl::follow(&host.node, host.as_ref(), &address, slot.as_deref());
        }) {
            eprintln!("rattled: cannot start receiver: {}", e);
            std::process::exit(1);
        }
    }
    println!("rattled: listening on {}", listen);
    let (address, port) = listen.rsplit_once(':').unwrap_or((listen.as_str(), "5432"));
    let mut server = vec![("data_directory", dir.clone()), ("listen_addresses", address.trim_matches(|c| matches!(c,'[' | ']')).to_string()),
        ("port", port.to_string()),
        ("max_connections", connections.to_string()),
        ("autovacuum", String::from(if autovacuum_on { "on" } else { "off" })),
        ("autovacuum_naptime", naptime.to_string())];
    // Pages of 8 kB, shown in the largest whole unit.
    if let Some(n) = frames { server.push(("shared_buffers", n.to_string())); }
    if let Some(n) = prepared { server.push(("max_prepared_transactions", n.to_string())); }
    let server = Arc::new(server);

    if autovacuum_on {
        if let Err(e) = autovacuum::start(engine.clone(), std::time::Duration::from_secs(u64::from(naptime))) {
            eprintln!("rattled: cannot start autovacuum: {}", e);
            std::process::exit(1);
        }
    }

    let slots = Arc::new(Slots::new(connections));
    let mut next_pid = 1u32;
    for stream in listener.incoming() {
        match stream {
            Ok(mut raw) => {
                let security = Arc::clone(&security);
                let control = match raw.try_clone() { Ok(s) => s, Err(_) => continue };
                // Before a thread is made for it.
                let Some(arrival) = Slots::arrive(&slots, &raw) else {
                    // Never wait on a socket here.
                    if raw.set_nonblocking(true).is_ok() {
                        let _ = raw.write_all(&wire::error_response("FATAL", "53300", slots::TOO_MANY));
                    }
                    continue;
                };
                let mut stream = Arc::new(TcpStream::new(raw));
                let pid = next_pid;
                next_pid = if next_pid >= 2_000_000_000 { 1 } else { next_pid.saturating_add(1) };
                let shared = Arc::clone(&engine);
                let policy = config.policy();
                let server = Arc::clone(&server);
                let sessions = Arc::clone(&sessions);
                let slots = Arc::clone(&slots);
                let started = thread::Builder::new().stack_size(LOGIN_STACK).spawn(move || {
                    // A disconnect or a failed write ends just this session.
                    let login = greet(&mut stream, &shared, &policy, &sessions, &security);
                    if let Ok(Some(login)) = login {
                        drop(arrival);
                        let started = thread::Builder::new().stack_size(engine::SESSION_STACK).spawn(move || {
                            let _ = serve(&mut stream, login, control, pid, &shared, &policy, &sessions, &slots, &security, &server);
                            if let Some(s) = Arc::get_mut(&mut stream) { s.close_notify(); }
                        });
                        if let Err(error) = started {
                            eprintln!("rattled: can't start session: {}", error);
                        }
                        return;
                    }
                    if let Some(s) = Arc::get_mut(&mut stream) {
                        if arrival.evicted() { let _ = fatal(s, "53300", slots::TOO_MANY); }
                        s.close_notify();
                    }
                });
                if let Err(error) = started {
                    eprintln!("rattled: can't start session: {}", error);
                }
            }
            Err(error) => eprintln!("rattled: accept failed: {}", error),
        }
    }
}

/// A client that has proved who it is.
struct Login {
    params: Vec<(String, String)>,
    role: engine::Admission,
    /// Whether the server offers TLS.
    tls: bool,
}

fn fatal(stream: &mut TcpStream, code: &str, message: &str) -> io::Result<()> {
    stream.write_all(&wire::error_response("FATAL", code, message))
}

fn fatal_detail(stream: &mut TcpStream, code: &str, message: &str, detail: &str) -> io::Result<()> {
    let mut out = Vec::new();
    wire::put_error(&mut out, &wire::Notice { severity: "FATAL", code, message, detail: Some(detail), hint: None, position: None, object: Default::default() });
    stream.write_all(&out)
}

/// Everything up to authentication. None if the connection ends there.
fn greet(socket: &mut Arc<TcpStream>, engine: &Shared, policy: &login::Policy, sessions: &Registry, security: &Security) -> io::Result<Option<Login>> {
    let stream = Arc::get_mut(socket).ok_or_else(||io::Error::from(io::ErrorKind::Other))?;
    // Send each protocol reply as soon as it is written. Without this,
    // Nagle holds the tail of the login reply for the client's delayed
    // ACK, adding about 40 ms to every connection.
    stream.set_nodelay(true)?;
    let deadline = login::Deadline::new(policy.timeout)?;
    stream.set_write_timeout(Some(policy.timeout))?;
    let identity = security.current.lock().map_err(|_| io::Error::from(io::ErrorKind::Other))?.clone();
    if let Some(proxy) = &security.proxy { proxy.receive(stream)?; }
    let mut negotiated = 0u8;
    loop {
        let mut header = [0u8; 4];
        deadline.read(stream, &mut header)?;
        if header.first() == Some(&22) && negotiated == 0 {
            if let Some(id) = &identity {
                stream.deadline(Some(deadline.remaining()?))?;
                stream.accept(id,&header)?;
                negotiated = 2;
                continue;
            }
            return Ok(None);
        }
        let length = match wire::startup_length(header).and_then(|n| n.checked_sub(4)) {
            Some(length) => length,
            None => return Ok(None),
        };
        let mut body = vec![0u8; length as usize];
        deadline.read(stream, &mut body)?;
        match wire::classify(&body) {
            Some(Startup::SslRequest) | Some(Startup::GssEncRequest) => {
                if negotiated >= 2 || body.len() != 4 {
                    return fatal(stream, "08P01", "too many encryption requests").map(|_| None);
                }
                if wire::classify(&body) == Some(Startup::SslRequest) {
                    if let Some(id) = &identity {
                        stream.write_all(b"S")?;
                        stream.deadline(Some(deadline.remaining()?))?;
                        stream.accept(id,b"")?;
                        negotiated = 2;
                        continue;
                    }
                }
                negotiated += 1;
                stream.write_all(b"N")?;
            }
            Some(Startup::Cancel) => {
                if let Some((id, key)) = wire::cancel_key(&body) {
                    sessions.cancel(id, key);
                }
                return Ok(None);
            }
            None => return Ok(None),
            Some(Startup::Unsupported(_)) => {
                return fatal(stream, "0A000", "unsupported frontend protocol: rattleDB speaks protocol 3.0").map(|_| None);
            }
            Some(Startup::Protocol3) => {
                let params = match wire::startup_params(&body) {
                    Ok(params) => params,
                    Err(error) => return fatal(stream, error.code, &error.message).map(|_| None),
                };
                let mut user = "";
                let mut database = None;
                let mut replication = "false";
                for (name, value) in &params {
                    match name.as_str() {
                        "user" => user = value.as_str(),
                        "replication" => replication = value.as_str(),
                        "database" => database = Some(value.as_str()),
                        "client_encoding" if !session::supports_encoding(value) => {
                            let message = format!("invalid value for parameter \"client_encoding\": \"{}\"", value);
                            return fatal(stream, "22023", &message).map(|_| None);
                        }
                        _ => {}
                    }
                }
                let database = database.filter(|name| !name.is_empty()).unwrap_or(user);
                let replicate = match replication {
                    "true" | "1" | "on" | "database" => true,
                    "false" | "0" | "off" => false,
                    _ => return fatal(stream, "22023", "invalid value for parameter replication").map(|_| None),
                };
                let role=match engine.admission(user,database) {
                    Ok(r)=>r,Err(e)=>return fatal(stream,e.code,&e.message).map(|_| None),
                };
                if !login::authenticate(stream, &deadline, policy, user, database, replicate,&role)? {
                    return Ok(None);
                }
                stream.deadline(None)?;
                deadline.clear(stream)?;
                return Ok(Some(Login { params, role, tls: identity.is_some() }));
            }
        }
    }
}

/// A logged-in client's session.
fn serve(socket: &mut Arc<TcpStream>, login: Login, control: std::net::TcpStream, pid: u32, engine: &Shared, policy: &login::Policy,
    sessions: &Registry, slots: &Arc<Slots>, security: &Security, server: &[(&str, String)]) -> io::Result<()> {
    let Login { params, role, tls } = login;
    let stream = Arc::get_mut(socket).ok_or_else(||io::Error::from(io::ErrorKind::Other))?;
    let (mut user, mut application, mut database, mut replication) = ("", "", None, "false");
    for (name, value) in &params {
        match name.as_str() {
            "user" => user = value.as_str(),
            "application_name" => application = value.as_str(),
            "replication" => replication = value.as_str(),
            "database" => database = Some(value.as_str()),
            _ => {}
        }
    }
    let database = database.filter(|name| !name.is_empty()).unwrap_or(user);
    // `greet` refused every other value.
    let replicate = !matches!(replication, "false" | "0" | "off");
    let admin=role.admin;
    let legacy=role.external && engine.replication_user.as_deref()==Some(user);
    if replicate && !admin && !role.replication && !legacy {
        return fatal(stream,"42501","must be superuser or replication role to start walsender");
    }
    if role.oid==0 {
        return fatal(stream,"28000",&format!("role \"{}\" does not exist",user));
    }
    if !role.login && !(role.external && (policy.file_user(user) || legacy && replicate)) {
        return fatal(stream,"28000",&format!("role \"{}\" is not permitted to log in",user));
    }
    // Walsenders are not among the sessions that max_connections counts.
    // The guard gives the slot back however this function returns.
    let _slot = if replicate { None } else {
        match Slots::take(slots, role.admin) {
            Ok(slot) => Some(slot),
            Err(message) => return fatal(stream,"53300",message),
        }
    };
    // PostgreSQL checks the database after the role: existence,
    // datallowconn, then CONNECT. A physical walsender has none.
    let routed = !replicate || replication == "database";
    let target = match &role.database {
        Some(t) => Some(t),
        None if routed => return fatal(stream,"3D000",&format!("database \"{}\" does not exist",database)),
        None => None,
    };
    let (datid, database_limit) = match target.filter(|_| routed) {
        Some(t) => {
            if !t.allow {
                return fatal(stream,"55000",&format!("database \"{}\" is not currently accepting connections",database));
            }
            if !role.connect {
                return fatal_detail(stream,"42501",&format!("permission denied for database \"{}\"",database),
                    "User does not have CONNECT privilege.");
            }
            (t.oid, t.limit)
        }
        None => (0, -1),
    };
    let space = if replicate { None } else {
        match engine.space(datid) {
            Some(space) => Some(space),
            None => return fatal(stream,"3D000",&format!("database \"{}\" does not exist",database)),
        }
    };
    let mut bytes = [0u8; 4];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let secret = u32::from_be_bytes(bytes);
    let flag = Arc::new(AtomicBool::new(false));
    let mut settings=engine::Settings::new(application);
    let peer = stream.peer_addr()?;
    settings.connection(tls,&security.ciphers,stream.encrypted,tls::cipher(stream.suite),
        peer.ip().to_string(),peer.port());
    for (name, value) in server { settings.describe_server(name,value); }
    let mut warnings = match role.configure(&mut settings,user) {
        Ok(warnings) => warnings,
        Err(e) => return fatal(stream,e.code,&e.message),
    };
    // What a stored setting names is looked up in the database: a role or database keeps its
    // login when it isn't there, a startup packet doesn't.
    if let Some(space) = &space {
        if let Err(e) = space.lock().schema.login_configuration(&mut settings) {
            if let Err(e) = settings.set_default("default_text_search_config","pg_catalog.english",true) {
                return fatal(stream,e.code,&e.message);
            }
            warnings.push(e);
        }
    }
    if let Err((code, message)) = session::startup_settings(&mut settings, &params) {
        return fatal(stream,code,&message);
    }
    if let Some(space) = &space {
        if let Err(e) = space.lock().schema.login_configuration(&mut settings) {
            return fatal(stream,e.code,&e.message);
        }
    }
    let application = settings.application_name().to_string();
    let application = application.as_str();
    let stopped = Arc::new(AtomicBool::new(false));
    let row = repl::Activity { pid, datid, database: if routed { database.to_string() } else { String::new() },
        application: application.to_string(), addr: peer.ip().to_string(), port: peer.port(),
        backend: if replicate { "walsender" } else { "client backend" }.to_string(), ..repl::Activity::default() };
    match sessions.register(row, &role, database_limit, secret, flag.clone(), stopped.clone(), control) {
        Ok(()) => {}
        Err("database") => return fatal(stream,"53300",&format!("too many connections for database \"{}\"",database)),
        Err(_) => return fatal(stream,"53300",&format!("too many connections for role \"{}\"",user)),
    }
    // Asked once: a promotion between the greeting and the session's
    // start would otherwise never be reported to the client.
    let standby = engine.node.standby();
    settings.begin(standby);
    settings.leave();
    let result = welcome(stream, pid, secret, user, standby,admin,&settings,&warnings)
        .and_then(|_| {
            if replicate {
                let stream = Arc::get_mut(socket).ok_or_else(||io::Error::from(io::ErrorKind::Other))?;
                let db = if replication == "database" { Some(database) } else { None };
                if let Err(e) = repl::serve(&engine.node, engine, stream, pid, application, db) {
                    return fatal(stream, e.code, &e.message);
                }
                return Ok(());
            }
            let space = space.ok_or_else(||io::Error::from(io::ErrorKind::Other))?;
            protocol::messages(socket, engine, space, flag, admin, settings, database, pid, sessions, stopped.clone())
        });
    sessions.remove(pid);
    if stopped.load(Ordering::Acquire) {
        if let Some(stream) = Arc::get_mut(socket) {
            return fatal(stream, "57P01", "terminating connection due to administrator command");
        }
    }
    result
}

fn welcome(stream: &mut TcpStream, pid: u32, secret: u32, user: &str, standby: bool, admin: bool, settings: &engine::Settings,
    warnings: &[SqlError]) -> io::Result<()> {
    let mut out = Vec::new();
    wire::put_authentication_ok(&mut out);
    for (name, value) in session::parameter_status(user) {
        let setting = match name {
            "in_hot_standby" if standby => "on",
            "is_superuser" if !admin => "off",
            "in_hot_standby" | "is_superuser" => value,
            _ => settings.value(name).unwrap_or(value),
        };
        wire::put_parameter_status(&mut out, name, setting);
    }
    wire::put_backend_key_data(&mut out, pid, secret);
    for warning in warnings {
        wire::put_notice(&mut out, &diagnostic("WARNING", warning, ""));
    }
    wire::put_ready_for_query(&mut out, b'I');
    stream.write_all(&out)
}

fn diagnostic<'a>(severity: &'a str, error: &'a SqlError, text: &str) -> wire::Notice<'a> {
    wire::Notice {
        severity,
        code: error.state(),
        message: session::ended_early(&error.message, text, error.position).unwrap_or(&error.message),
        detail: error.detail.as_deref(),
        // An empty hint says that PostgreSQL gives none here.
        hint: if error.hint.is_some() { error.hint.as_deref().filter(|hint| !hint.is_empty()) } else if error.code == "42883" && error.message.starts_with("function ") {
            Some("No function matches the given name and argument types. You might need to add explicit type casts.")
        } else if error.message.starts_with("set-returning functions are not allowed in") || error.message.starts_with("aggregate function calls cannot contain set-returning") {
            Some("You might be able to move the set-returning function into a LATERAL FROM item.")
        } else { None },
        position: error.position.map(|offset| session::character_position(text, offset)),
        object: error.object.as_deref().map_or_else(Default::default, |o| wire::Objects {
            schema: &o.schema, table: &o.table, column: &o.column, datatype: &o.datatype, constraint: &o.constraint, routine: &o.routine,
        }),
    }
}

fn flush_large(stream: &mut TcpStream, out: &mut Vec<u8>) -> io::Result<()> {
    if out.len() >= OUTPUT_LIMIT {
        stream.flush_batch(out,true)?;
    }
    Ok(())
}
