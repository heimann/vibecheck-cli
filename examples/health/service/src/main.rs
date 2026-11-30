//! `health-service [addr]`: serves the sample health records API, one
//! connection at a time, with the data in memory.

use std::net::TcpListener;

use health_core::Store;
use health_service::http::{read_request, write_response, Response};
use health_service::{handle, log_line};

/// The export's "as of" year. Fixed so the sample's output is repeatable.
const YEAR: u16 = 2026;

fn main() {
    let addr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:8080".to_string());
    let listener = match TcpListener::bind(&addr) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("health-service: cannot listen on {addr}: {e}");
            std::process::exit(2);
        }
    };
    eprintln!("health-service: listening on {addr}");
    let mut store = Store::new();
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let resp = match read_request(&mut stream) {
            Ok(req) => {
                let resp = handle(&mut store, &req, YEAR);
                eprintln!("{}", log_line(&req, &resp));
                resp
            }
            Err(e) => {
                eprintln!("bad request: {e}");
                Response::text(400, "bad request")
            }
        };
        if let Err(e) = write_response(&mut stream, &resp) {
            eprintln!("cannot reply: {e}");
        }
    }
}
