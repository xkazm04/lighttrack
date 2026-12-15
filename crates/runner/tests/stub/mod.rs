//! A loopback HTTP server an integration test answers from a closure: the LightTrack API, a model
//! provider, or both, with every request recorded.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use serde_json::Value;

/// One request as the server read it: method, path with its query, JSON body.
#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub body: Value,
}

pub type Log = Arc<Mutex<Vec<Request>>>;

fn read_request(s: &mut TcpStream) -> Option<Request> {
    let (mut buf, mut chunk) = (Vec::new(), [0u8; 8192]);
    let head_end = loop {
        let n = s.read(&mut chunk).ok().filter(|n| *n > 0)?;
        buf.extend_from_slice(&chunk[..n]);
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let len = head
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
        .unwrap_or(0);
    while buf.len() < head_end + len {
        let n = s.read(&mut chunk).ok().filter(|n| *n > 0)?;
        buf.extend_from_slice(&chunk[..n]);
    }
    let mut first = head.lines().next()?.split_whitespace();
    Some(Request {
        method: first.next()?.to_string(),
        path: first.next()?.to_string(),
        body: serde_json::from_slice(&buf[head_end..]).unwrap_or(Value::Null),
    })
}

/// Serve `answer` on a loopback port: `None` is a 404. Returns the base URL and the request log.
pub fn serve(answer: impl Fn(&Request) -> Option<Value> + Send + Sync + 'static) -> (String, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let (log, answer) = (Log::default(), Arc::new(answer));
    let seen = log.clone();
    std::thread::spawn(move || {
        for mut conn in listener.incoming().flatten() {
            let (seen, answer) = (seen.clone(), answer.clone());
            std::thread::spawn(move || {
                let Some(req) = read_request(&mut conn) else {
                    return;
                };
                let out = answer(&req);
                seen.lock().expect("request log").push(req);
                let status = if out.is_some() { 200 } else { 404 };
                let body = out.map_or_else(|| "{}".to_string(), |v| v.to_string());
                let _ = write!(
                    conn,
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    (base, log)
}
