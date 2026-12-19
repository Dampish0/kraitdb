//! kraitd, the Krait server.
//!
//! Milestone M0: it accepts PostgreSQL connections, declines TLS, and tells each client that
//! queries aren't supported yet.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;

use wire::Startup;

const VERSION: &str = "0.0.0";
const DEFAULT_LISTEN: &str = "127.0.0.1:5432";

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let listen = if arguments.len() == 3 && arguments[1] == "--listen" {
        arguments[2].clone()
    } else if arguments.len() == 1 {
        String::from(DEFAULT_LISTEN)
    } else {
        eprintln!("usage: kraitd [--listen ADDRESS:PORT]");
        std::process::exit(2);
    };

    let listener = match TcpListener::bind(listen.as_str()) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("kraitd: can't listen on {}: {}", listen, error);
            std::process::exit(1);
        }
    };
    println!("kraitd {}: listening on {}", VERSION, listen);

    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                thread::spawn(move || serve(stream));
            }
            Err(error) => eprintln!("kraitd: accept failed: {}", error),
        }
    }
}

/// Answers one connection's startup packets, then closes it.
fn serve(mut stream: TcpStream) {
    loop {
        let mut header = [0u8; 4];
        if stream.read_exact(&mut header).is_err() {
            return;
        }
        let length = match wire::startup_length(header) {
            Some(length) => length,
            None => return,
        };
        let mut body = vec![0u8; (length - 4) as usize];
        if stream.read_exact(&mut body).is_err() {
            return;
        }
        match wire::classify(&body) {
            Some(Startup::SslRequest) | Some(Startup::GssEncRequest) => {
                if stream.write_all(b"N").is_err() {
                    return;
                }
            }
            Some(Startup::Protocol3) => {
                let message = "krait 0.0.0 accepts connections but can't run queries yet";
                let _ = stream.write_all(&wire::error_response("FATAL", "0A000", message));
                return;
            }
            Some(Startup::Unsupported(_)) => {
                let message = "unsupported frontend protocol: Krait speaks protocol 3.0";
                let _ = stream.write_all(&wire::error_response("FATAL", "0A000", message));
                return;
            }
            Some(Startup::Cancel) | None => return,
        }
    }
}
