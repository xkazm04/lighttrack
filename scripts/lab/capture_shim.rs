//! Lab capture shim: a pass-through stand-in for `claude.exe` / `codex.exe` that records each call.
//!
//! A compare run persists every verdict, its tokens, latency and cost, but not the candidate's own
//! text, and a case recording needs that text. Pointing `LIGHTTRACK_CLAUDE_BIN` /
//! `LIGHTTRACK_CODEX_BIN` at a copy of this binary taps it without changing the runner: argv, stdin
//! and exit code pass through untouched, stdout and stderr are relayed after the child exits.
//!
//! The real binary comes from `LT_CAPTURE_REAL_<STEM>` (the shim's own file stem, upper-cased, so
//! one build copied to `claude.exe` and `codex.exe` serves both), and each call is written as its own
//! JSON file under `LT_CAPTURE_DIR`. Build: `rustc -O scripts/lab/capture_shim.rs -o <dir>/claude.exe`.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn main() {
    let me = std::env::current_exe().expect("current_exe");
    let stem = me
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("bin")
        .to_string();
    let var = format!("LT_CAPTURE_REAL_{}", stem.to_uppercase());
    let real = std::env::var(&var).unwrap_or_else(|_| {
        eprintln!("capture shim: {var} is not set");
        std::process::exit(127)
    });
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut stdin = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut stdin);

    let started = now_ms();
    let mut child = Command::new(&real)
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| {
            eprintln!("capture shim: spawning {real}: {e}");
            std::process::exit(127)
        });
    // Fed from a thread: a prompt larger than the pipe buffer would otherwise deadlock against a
    // child that is already filling its stdout.
    let mut pipe = child.stdin.take().expect("piped stdin");
    let feed = stdin.clone();
    let writer = std::thread::spawn(move || {
        let _ = pipe.write_all(&feed);
    });
    let out = child.wait_with_output().unwrap_or_else(|e| {
        eprintln!("capture shim: waiting on {real}: {e}");
        std::process::exit(127)
    });
    let _ = writer.join();
    let ended = now_ms();
    let code = out.status.code().unwrap_or(-1);

    if let Ok(dir) = std::env::var("LT_CAPTURE_DIR") {
        let argv = args.iter().map(|a| esc(a)).collect::<Vec<_>>().join(",");
        let rec = format!(
            "{{\"bin\":{},\"args\":[{argv}],\"stdin\":{},\"stdout\":{},\"stderr\":{},\"exit\":{code},\"started_ms\":{started},\"ended_ms\":{ended}}}\n",
            esc(&stem),
            esc(&String::from_utf8_lossy(&stdin)),
            esc(&String::from_utf8_lossy(&out.stdout)),
            esc(&String::from_utf8_lossy(&out.stderr)),
        );
        let path = std::path::Path::new(&dir)
            .join(format!("{stem}-{started}-{}.json", std::process::id()));
        if let Err(e) = std::fs::write(&path, rec) {
            eprintln!("capture shim: writing {}: {e}", path.display());
        }
    }
    let _ = std::io::stdout().write_all(&out.stdout);
    let _ = std::io::stderr().write_all(&out.stderr);
    std::process::exit(code);
}
