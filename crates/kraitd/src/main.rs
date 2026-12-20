//! kraitd, the Krait server. Each connection owns a session and shares the M1 engine.

mod session;
mod login;

use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::UNIX_EPOCH;

use engine::{Engine, QueryResult};
use types::SqlError;
use wire::{Frontend, Startup};

const DEFAULT_LISTEN: &str = "127.0.0.1:5432";
const OUTPUT_LIMIT: usize = 64 * 1024;

fn usage() -> ! {
    eprintln!("usage: kraitd [--listen ADDRESS:PORT] [--hba FILE] [--users FILE] [--authentication-timeout SECONDS]");
    eprintln!("       kraitd --make-verifier USER");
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
    let mut args = std::env::args().skip(1);
    let mut listen = None;
    let mut hba = None;
    let mut users = None;
    let mut timeout = None;
    while let Some(flag) = args.next() {
        let value = match args.next() {
            Some(value) => value,
            None => usage(),
        };
        match flag.as_str() {
            "--listen" if listen.is_none() => listen = Some(value),
            "--hba" if hba.is_none() => hba = Some(value),
            "--users" if users.is_none() => users = Some(value),
            "--authentication-timeout" if timeout.is_none() => match value.parse::<u64>() {
                Ok(n) if n > 0 && n <= 600 => timeout = Some(n),
                _ => usage(),
            },
            "--make-verifier" if listen.is_none() && hba.is_none() && users.is_none()
                && timeout.is_none() && args.next().is_none() => {
                match make_verifier(&value) {
                    Ok(record) => println!("{}", record),
                    Err(error) => {
                        eprintln!("kraitd: {}", error);
                        std::process::exit(1);
                    }
                }
                return;
            }
            _ => usage(),
        }
    }
    let listen = listen.unwrap_or_else(|| String::from(DEFAULT_LISTEN));
    let policy = match login::Policy::load(hba, users, timeout.unwrap_or(60)) {
        Ok(policy) => Arc::new(policy),
        Err(error) => {
            eprintln!("kraitd: {}", error);
            std::process::exit(1);
        }
    };
    let listener = match TcpListener::bind(listen.as_str()) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("kraitd: can't listen on {}: {}", listen, error);
            std::process::exit(1);
        }
    };
    println!("kraitd: listening on {}", listen);

    let engine = Arc::new(Mutex::new(Engine::new()));
    let mut next_pid = 1u32;
    for stream in listener.incoming() {
        match stream {
            Ok(mut stream) => {
                let pid = next_pid;
                next_pid = next_pid.wrapping_add(1).max(1);
                let shared = Arc::clone(&engine);
                let policy = Arc::clone(&policy);
                let started = thread::Builder::new().stack_size(8 * 1024 * 1024).spawn(move || {
                    // A disconnect or a failed write ends just this session.
                    let _ = serve(&mut stream, pid, &shared, &policy);
                });
                if let Err(error) = started {
                    eprintln!("kraitd: can't start session: {}", error);
                }
            }
            Err(error) => eprintln!("kraitd: accept failed: {}", error),
        }
    }
}

fn fatal(stream: &mut TcpStream, code: &str, message: &str) -> io::Result<()> {
    stream.write_all(&wire::error_response("FATAL", code, message))
}

fn serve(stream: &mut TcpStream, pid: u32, engine: &Mutex<Engine>, policy: &login::Policy) -> io::Result<()> {
    let deadline = login::Deadline::new(policy.timeout)?;
    stream.set_write_timeout(Some(policy.timeout))?;
    let mut negotiated = 0u8;
    loop {
        let mut header = [0u8; 4];
        deadline.read(stream, &mut header)?;
        let length = match wire::startup_length(header).and_then(|n| n.checked_sub(4)) {
            Some(length) => length,
            None => return Ok(()),
        };
        let mut body = vec![0u8; length as usize];
        deadline.read(stream, &mut body)?;
        match wire::classify(&body) {
            Some(Startup::SslRequest) | Some(Startup::GssEncRequest) => {
                if negotiated >= 2 {
                    return fatal(stream, "08P01", "too many encryption requests");
                }
                negotiated += 1;
                stream.write_all(b"N")?;
            }
            Some(Startup::Cancel) | None => return Ok(()),
            Some(Startup::Unsupported(_)) => {
                return fatal(stream, "0A000", "unsupported frontend protocol: Krait speaks protocol 3.0");
            }
            Some(Startup::Protocol3) => {
                let params = match wire::startup_params(&body) {
                    Ok(params) => params,
                    Err(error) => return fatal(stream, error.code, &error.message),
                };
                let mut user = "";
                let mut application = "";
                let mut database = None;
                for (name, value) in &params {
                    match name.as_str() {
                        "user" => user = value.as_str(),
                        "application_name" => application = value.as_str(),
                        "database" => database = Some(value.as_str()),
                        "client_encoding" if !session::supports_encoding(value) => {
                            let message = format!("invalid value for parameter \"client_encoding\": \"{}\"", value);
                            return fatal(stream, "22023", &message);
                        }
                        _ => {}
                    }
                }
                let database = database.filter(|name| !name.is_empty()).unwrap_or(user);
                if !login::authenticate(stream, &deadline, policy, user, database)? {
                    return Ok(());
                }
                deadline.clear(stream)?;
                welcome(stream, pid, user, application)?;
                break;
            }
        }
    }
    messages(stream, engine)
}

fn welcome(stream: &mut TcpStream, pid: u32, user: &str, application: &str) -> io::Result<()> {
    let mut out = Vec::new();
    wire::put_authentication_ok(&mut out);
    for (name, value) in session::parameter_status(user, application) {
        wire::put_parameter_status(&mut out, name, value);
    }
    // CancelRequest is ignored in M1, so the key is only a placeholder.
    let secret = match UNIX_EPOCH.elapsed() {
        Ok(elapsed) => elapsed.subsec_nanos(),
        Err(_) => pid,
    };
    wire::put_backend_key_data(&mut out, pid, secret);
    wire::put_ready_for_query(&mut out, b'I');
    stream.write_all(&out)
}

fn messages(stream: &mut TcpStream, engine: &Mutex<Engine>) -> io::Result<()> {
    let mut awaiting_sync = false;
    loop {
        let mut header = [0u8; 5];
        stream.read_exact(&mut header)?;
        let (tag, length) = match wire::message_header(header) {
            Ok(frame) => frame,
            Err(error) => return fatal(stream, error.code, &error.message),
        };
        // Take caps the read at this frame. read_to_end grows the buffer as bytes arrive.
        let mut body = Vec::new();
        if (&mut *stream).take(length as u64).read_to_end(&mut body)? != length {
            return Ok(());
        }
        if awaiting_sync && tag != b'S' && tag != b'X' {
            continue;
        }
        let message = wire::decode(tag, &body);
        drop(body);
        match message {
            Err(error) => return fatal(stream, error.code, &error.message),
            Ok(Frontend::Terminate) => return Ok(()),
            Ok(Frontend::Flush) => {}
            Ok(Frontend::Sync) => {
                awaiting_sync = false;
                let mut out = Vec::new();
                wire::put_ready_for_query(&mut out, b'I');
                stream.write_all(&out)?;
            }
            Ok(Frontend::Extended(_)) => {
                let message = "the extended query protocol is not supported yet; use simple queries";
                stream.write_all(&wire::error_response("ERROR", "0A000", message))?;
                awaiting_sync = true;
            }
            Ok(Frontend::Unknown(tag)) => {
                return fatal(stream, "08P01", &format!("invalid frontend message type {}", tag));
            }
            Ok(Frontend::Query(text)) => query(stream, engine, &text)?,
        }
    }
}

fn diagnostic<'a>(severity: &'a str, error: &'a SqlError, text: &str) -> wire::Notice<'a> {
    wire::Notice {
        severity,
        code: error.code,
        message: &error.message,
        detail: error.detail.as_deref(),
        hint: None,
        position: error.position.map(|offset| session::character_position(text, offset)),
    }
}

fn query(stream: &mut TcpStream, engine: &Mutex<Engine>, text: &str) -> io::Result<()> {
    let mut out = Vec::new();
    match sql::parse(text) {
        Err(error) => wire::put_error(&mut out, &diagnostic("ERROR", &error, text)),
        Ok(statements) if statements.is_empty() => wire::put_empty_query_response(&mut out),
        Ok(statements) => {
            // The statements of one Query message run as a batch, PostgreSQL's implicit
            // transaction: if one fails, the changes of the ones before it are undone too.
            // M1 holds the engine for the whole message, so batches never interleave.
            let mut locked = match engine.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            locked.begin_batch();
            let mut ok = true;
            for statement in &statements {
                // Send the previous result before executing the next statement. The last
                // result shares its write with ReadyForQuery.
                if !out.is_empty() {
                    if let Err(e) = stream.write_all(&out) {
                        locked.end_batch(false);
                        return Err(e);
                    }
                    out.clear();
                }
                match locked.execute(statement) {
                    Ok(result) => {
                        if let Err(e) = put_result(stream, &mut out, text, result) {
                            locked.end_batch(false);
                            return Err(e);
                        }
                    }
                    Err(error) => {
                        wire::put_error(&mut out, &diagnostic("ERROR", &error, text));
                        ok = false;
                        break;
                    }
                }
            }
            locked.end_batch(ok);
        }
    }
    wire::put_ready_for_query(&mut out, b'I');
    stream.write_all(&out)
}

fn flush_large(stream: &mut TcpStream, out: &mut Vec<u8>) -> io::Result<()> {
    if out.len() >= OUTPUT_LIMIT {
        stream.write_all(out)?;
        out.clear();
    }
    Ok(())
}

fn put_result(stream: &mut TcpStream, out: &mut Vec<u8>, text: &str, result: QueryResult) -> io::Result<()> {
    for notice in &result.notices {
        wire::put_notice(out, &diagnostic(notice.severity, &notice.error, text));
        flush_large(stream, out)?;
    }
    if let Some(columns) = &result.columns {
        let mut fields = Vec::new();
        for column in columns {
            fields.push(wire::Field {
                name: &column.name,
                table_oid: column.table_oid,
                column: column.column_number,
                type_oid: column.type_oid,
                type_size: column.type_size,
                type_modifier: column.type_modifier,
            });
        }
        wire::put_row_description(out, &fields);
        flush_large(stream, out)?;
    }
    for row in result.rows {
        let mut values = Vec::new();
        for value in &row {
            values.push(value.as_ref().map(|s| s.as_bytes()));
        }
        wire::put_data_row(out, &values);
        flush_large(stream, out)?;
    }
    wire::put_command_complete(out, &result.tag);
    Ok(())
}
