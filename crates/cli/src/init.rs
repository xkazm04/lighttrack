//! `lt init` — wire a project into this directory: check the API, create (or reuse) the project,
//! mint an ingest key when the API enforces auth, and write `.env.lighttrack` plus a starter
//! rubric. Never overwrites a file without `--force`.

pub(crate) mod files;
mod project_id;

use std::path::Path;

use anyhow::{anyhow, bail, Result};
use reqwest::Method;
use serde_json::json;

use crate::cli::{Cli, InitArgs};
use crate::doctor::probe::{self, Api, AuthMode, DOWN_FIX};
use files::{GitIgnored, Outcome, ENV_FILE, RUBRIC_FILE};

pub(crate) fn run(cli: &Cli, args: &InitArgs) -> Result<()> {
    let dir = std::env::current_dir()?;
    let api = Api::new(&cli.base);
    match api.get("/health", None) {
        Ok(r) if r.success() => println!("api      {} is up", api.base()),
        Ok(r) => bail!(
            "{} answered /health with HTTP {}: {}\nfix: run `lt doctor` to see which link is broken",
            api.base(),
            r.status,
            r.message()
        ),
        Err(e) => bail!("cannot reach {}: {e}\nfix: {DOWN_FIX}", api.base()),
    }

    let mode = probe::auth_mode(&api);
    let id = match &args.project {
        Some(p) => {
            project_id::validate(p).map_err(|e| anyhow!("--project {p:?}: {e}"))?;
            p.clone()
        }
        None => project_id::sanitize(&dir_name(&dir)),
    };
    if mode == AuthMode::Enforced && cli.key.is_none() {
        bail!(
            "this API enforces auth, and creating a project and minting its key are admin calls.\n\
             fix: rerun with the admin key (the API's LIGHTTRACK_ADMIN_KEY): \
             `lt --key <admin-key> init` or set LIGHTTRACK_KEY=<admin-key> for this one command"
        );
    }
    ensure_project(&api, cli.key.as_deref(), &id)?;

    let env_path = dir.join(ENV_FILE);
    let key = match &mode {
        AuthMode::Enforced if env_path.exists() && !args.force => {
            println!("key      not minted: {ENV_FILE} already exists (pass --force to mint a fresh key and rewrite it)");
            None
        }
        AuthMode::Enforced => Some(mint_key(&api, cli.key.as_deref(), &id)?),
        AuthMode::Dev => {
            println!(
                "auth     dev mode: the API accepts every request, so no key is minted. To enforce: \
                 restart it with LIGHTTRACK_AUTH_MODE=enforced and LIGHTTRACK_ADMIN_KEY=<secret>, \
                 then `lt --key <admin-key> init --force`"
            );
            None
        }
        AuthMode::Unknown(why) => {
            println!("auth     could not tell the auth mode ({why}); no key minted — `lt doctor` will say more");
            None
        }
    };

    let env = files::env_contents(api.base(), &id, key.as_deref());
    let env_outcome = files::write_file(&env_path, &env, args.force).map_err(|e| {
        // The key exists nowhere else: losing the write must not lose the secret too.
        match &key {
            Some(k) => anyhow!("could not write {ENV_FILE}: {e}\nthe minted key, shown once: {k}"),
            None => anyhow!("could not write {ENV_FILE}: {e}"),
        }
    })?;
    report(ENV_FILE, &env_outcome);
    let rubric_outcome =
        files::write_file(&dir.join(RUBRIC_FILE), files::RUBRIC_EXAMPLE, args.force)?;
    report(RUBRIC_FILE, &rubric_outcome);
    if env_outcome == Outcome::Skipped || rubric_outcome == Outcome::Skipped {
        println!("         (skipped files were left as they were; --force rewrites them)");
    }

    // A skipped file can still hold a key from an earlier run; judge by what is on disk.
    let holds_key = std::fs::read_to_string(&env_path)
        .is_ok_and(|t| t.lines().any(|l| l.starts_with("LIGHTTRACK_KEY=")));
    git_hygiene(&dir, holds_key);
    next_steps(&id, mode == AuthMode::Enforced);
    Ok(())
}

fn dir_name(dir: &Path) -> String {
    dir.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Create the project, or reuse it when the id is taken (409) — rerunning `init` is normal.
fn ensure_project(api: &Api, key: Option<&str>, id: &str) -> Result<()> {
    let body = json!({ "id": id, "name": id });
    let r = api
        .send(Method::POST, "/v1/projects", key, Some(body))
        .map_err(|e| anyhow!("creating project '{id}': {e}\nfix: {DOWN_FIX}"))?;
    match r.status {
        s if (200..300).contains(&s) => println!("project  created '{id}'"),
        409 => println!("project  reusing '{id}' (it already exists)"),
        401 | 403 => bail!(
            "creating project '{id}' was refused ({}): it needs the admin key.\nfix: \
             `lt --key <admin-key> init`; if LIGHTTRACK_KEY holds a project key, the admin key \
             must replace it for this command",
            r.message()
        ),
        s => bail!("creating project '{id}' failed: HTTP {s}: {}", r.message()),
    }
    Ok(())
}

/// An ingest-only key: it is what ships inside the app, and it cannot read prompts back.
fn mint_key(api: &Api, admin: Option<&str>, id: &str) -> Result<String> {
    let body = json!({ "name": "lt-init", "scopes": ["ingest"] });
    let r = api
        .send(
            Method::POST,
            &format!("/v1/projects/{id}/keys"),
            admin,
            Some(body),
        )
        .map_err(|e| anyhow!("minting a key for '{id}': {e}"))?;
    if !r.success() {
        bail!(
            "minting a key for '{id}' failed: HTTP {}: {}\nfix: `lt --key <admin-key> init --force`",
            r.status,
            r.message()
        );
    }
    let v = r.json();
    let key = v["key"]
        .as_str()
        .ok_or_else(|| anyhow!("the key response carried no `key` field"))?;
    println!(
        "key      minted ingest-only key {}… (id {}); it is shown once and saved only to {ENV_FILE}",
        v["prefix"].as_str().unwrap_or(""),
        v["id"].as_str().unwrap_or("?")
    );
    Ok(key.to_string())
}

fn report(file: &str, outcome: &Outcome) {
    let word = match outcome {
        Outcome::Created => "wrote",
        Outcome::Overwritten => "overwrote",
        Outcome::Skipped => "skipped",
    };
    println!("file     {word} {file}");
}

/// Warn, never edit `.gitignore`: which ignore file the line belongs in is the operator's call.
fn git_hygiene(dir: &Path, holds_key: bool) {
    let stakes = if holds_key {
        "it holds the only copy of a secret"
    } else {
        "it will hold a key once auth is enforced"
    };
    match files::git_ignored(dir, ENV_FILE) {
        GitIgnored::Yes => println!("git      {ENV_FILE} is git-ignored"),
        GitIgnored::No => println!(
            "git      WARNING: {ENV_FILE} is NOT git-ignored and {stakes}. Add this line to \
             .gitignore:\n         {ENV_FILE}"
        ),
        GitIgnored::NotARepo => println!(
            "git      not a git repository; if this directory becomes one, add `{ENV_FILE}` to \
             .gitignore ({stakes})"
        ),
        GitIgnored::Unknown(why) => println!(
            "git      could not check ({why}); make sure {ENV_FILE} stays out of version control"
        ),
    }
}

fn next_steps(id: &str, enforced: bool) {
    println!(
        "\nNext:\n  \
         1. load the env:   bash: set -a; . ./{ENV_FILE}; set +a\n                     \
         PowerShell: Get-Content {ENV_FILE} | ? {{ $_ -match '^[A-Z_]+=' }} | % {{ $k,$v = $_ -split '=',2; Set-Item \"env:$k\" $v }}\n  \
         2. track your app: pip install ./clients/python   (from a LightTrack checkout), then\n                     \
         import lighttrack.auto   # one line: patches the OpenAI / Anthropic / Gemini SDKs\n  \
         3. add a rubric:   lt rubrics create --project {id} --file {RUBRIC_FILE}\n  \
         4. see a judged run without spending tokens:   lt demo\n  \
         5. check every link:   lt doctor --project {id}"
    );
    if enforced {
        println!(
            "  The key in {ENV_FILE} is ingest-only, for your app: run lt's own verbs (rubrics, \
             doctor, reads) with the admin key or a read-scoped one."
        );
    }
}
