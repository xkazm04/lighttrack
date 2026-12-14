//! `lt ui` — print the local web viewer's URL and open it in the default browser.
//!
//! The API is asked first: a browser pointed at a port nothing listens on shows the browser's own
//! error page, which says nothing about LightTrack, so a dead API gets the start command instead.
//! The browser is launched with the URL as one argument to a fixed program, never through a shell,
//! and only for an `http`/`https` URL: `--base` comes from a flag or the environment, and a value
//! like `file:///…` or one carrying shell metacharacters must not become something else on the way.

use anyhow::Result;
use reqwest::Url;

use crate::cli::{Cli, UiArgs};
use crate::doctor::probe::{self, Api, AuthMode, DOWN_FIX};

/// Where the viewer lives under `base`. Shared with `lt demo`, so both print the same address.
pub(crate) fn viewer_url(base: &str) -> String {
    crate::http::url(base, "/ui/")
}

pub(crate) fn run(cli: &Cli, args: &UiArgs) -> Result<()> {
    let page = viewer_url(&cli.base);
    let api = Api::new(&cli.base);
    match api.get("/health", None) {
        Ok(r) if r.success() => {}
        // A degraded store still serves the page, which states what it could not read.
        Ok(r) if r.status == 503 => {
            eprintln!(
                "note: the API at {} is up but degraded; `lt doctor` says why",
                cli.base
            )
        }
        Ok(r) => {
            eprintln!(
                "lt ui: {} answered /health with HTTP {}; check that --base / LIGHTTRACK_URL \
                 points at a LightTrack API",
                cli.base, r.status
            );
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("lt ui: the API is not reachable at {}: {e}", cli.base);
            eprintln!("  fix: {DOWN_FIX}");
            std::process::exit(1);
        }
    }
    println!("{page}");
    if probe::auth_mode(&api) == AuthMode::Enforced {
        eprintln!(
            "note: this API enforces auth; the page asks for a read key and keeps it in that tab only"
        );
    }
    if args.no_open {
        return Ok(());
    }
    if let Err(why) = open(&page) {
        eprintln!("could not open a browser ({why}); open the URL above yourself");
    }
    Ok(())
}

/// The URL as it will be handed to the browser, or why it will not be. Parsing normalises it
/// (spaces and quotes percent-encoded), and the normalised form is what gets launched.
fn launchable(raw: &str) -> Result<Url, String> {
    let url = Url::parse(raw).map_err(|e| format!("not a URL: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "refusing to open a `{}:` URL; only http and https",
            url.scheme()
        ));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err("the URL names no host".into());
    }
    Ok(url)
}

/// The program and arguments that open `url` on `os` (`std::env::consts::OS`), with the URL as its
/// own argument: `rundll32 url.dll,FileProtocolHandler` rather than `cmd /c start`, which would
/// read `&` in a query string as a command separator.
fn opener(os: &str, url: &str) -> Option<(&'static str, Vec<String>)> {
    match os {
        "windows" => Some((
            "rundll32",
            vec!["url.dll,FileProtocolHandler".into(), url.into()],
        )),
        "macos" => Some(("open", vec![url.into()])),
        "linux" | "freebsd" | "openbsd" | "netbsd" | "dragonfly" => {
            Some(("xdg-open", vec![url.into()]))
        }
        _ => None,
    }
}

fn open(raw: &str) -> Result<(), String> {
    let url = launchable(raw)?;
    let os = std::env::consts::OS;
    let (program, argv) = opener(os, url.as_str()).ok_or_else(|| format!("no opener for {os}"))?;
    // Not waited on: `xdg-open` can run a browser in the foreground and would hold the terminal.
    std::process::Command::new(program)
        .args(&argv)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("{program}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_viewer_url_tolerates_a_pasted_trailing_slash() {
        assert_eq!(
            viewer_url("http://127.0.0.1:8787"),
            "http://127.0.0.1:8787/ui/"
        );
        assert_eq!(
            viewer_url("https://lt.example.com/"),
            "https://lt.example.com/ui/"
        );
    }

    #[test]
    fn only_http_and_https_are_launched() {
        assert!(launchable("http://127.0.0.1:8787/ui/").is_ok());
        assert!(launchable("HTTPS://lt.example.com/ui/").is_ok());
        for bad in [
            "file:///etc/passwd/ui/",
            "javascript:alert(1)//ui/",
            "ms-settings:/ui/",
            "127.0.0.1:8787/ui/",
            "not a url",
        ] {
            assert!(launchable(bad).is_err(), "{bad} must be refused");
        }
    }

    #[test]
    fn shell_metacharacters_are_encoded_not_passed_through() {
        let u = launchable("http://127.0.0.1:8787/ui/?a=1&b=\"x y\"").expect("http");
        let s = u.as_str();
        assert!(!s.contains(' ') && !s.contains('"'), "{s}");
        // `&` stays literal, which is why no shell may ever see the URL.
        assert!(s.contains('&'), "{s}");
    }

    #[test]
    fn the_url_is_one_argument_to_a_fixed_program() {
        let url = "http://127.0.0.1:8787/ui/?a=1&b=2";
        let (p, a) = opener("windows", url).expect("windows");
        assert_eq!(
            (p, a.as_slice()),
            (
                "rundll32",
                &["url.dll,FileProtocolHandler".into(), url.to_string()][..]
            )
        );
        assert_eq!(opener("macos", url), Some(("open", vec![url.to_string()])));
        assert_eq!(
            opener("linux", url),
            Some(("xdg-open", vec![url.to_string()]))
        );
        assert_eq!(opener("plan9", url), None);
    }
}
