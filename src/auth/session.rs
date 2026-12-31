use super::{Credentials, authenticated_url, client, default_server, profiles};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env,
    io::{self, IsTerminal, Write},
};

fn token_input() -> Result<String> {
    if !io::stdin().is_terminal() {
        let mut token = String::new();
        io::stdin().read_line(&mut token)?;
        return Ok(token.trim().into());
    }
    use crossterm::{
        event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
        terminal,
    };
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = terminal::disable_raw_mode();
            eprintln!();
        }
    }
    terminal::enable_raw_mode().context("Cannot hide input; use --token-stdin with a pipe")?;
    let _restore = Restore;
    eprint!("Personal access token: ");
    io::stderr().flush()?;
    let mut token = String::new();
    loop {
        match event::read()? {
            Event::Paste(text) => token.push_str(&text),
            Event::Key(key) if key.kind != KeyEventKind::Release => match key.code {
                KeyCode::Enter => return Ok(token.trim().into()),
                KeyCode::Backspace => {
                    token.pop();
                }
                KeyCode::Esc => bail!("Login cancelled"),
                KeyCode::Char('c' | 'd') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    bail!("Login cancelled")
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => token.push(c),
                _ => {}
            },
            _ => {}
        }
    }
}

fn verify(mut creds: Credentials) -> Result<Credentials> {
    creds.validate()?;
    let server = authenticated_url(&creds.server)?;
    let http = client(&server, 30)?;
    for endpoint in [
        "api/v1/auth/cli/login",
        "api/v1/auth/cli-login",
        "auth/verify-token",
    ] {
        let url = format!("{}/{endpoint}", creds.server.trim_end_matches('/'));
        let body = if endpoint == "auth/verify-token" {
            json!({"email":creds.email,"token":creds.token})
        } else {
            json!({"email":creds.email,"pat":creds.token})
        };
        let response = http
            .post(creds.destination(&url)?)
            .json(&body)
            .send()
            .context("Could not contact authentication server")?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            continue;
        }
        if !status.is_success() {
            return Err(creds.http_error(&response, "Authentication failed"));
        }
        // Never print server error bodies: they can contain the submitted token.
        let data: Value = response.json().context("Invalid authentication response")?;
        let user = data.pointer("/data/user").or_else(|| data.get("user"));
        let mut accepted = false;
        for flag in [
            "/success",
            "/valid",
            "/authenticated",
            "/data/success",
            "/data/valid",
            "/data/authenticated",
        ] {
            if let Some(value) = data.pointer(flag) {
                ensure!(value == true, "Authentication rejected");
                accepted = true;
            }
        }
        let username = user
            .and_then(|u| u["username"].as_str())
            .or_else(|| data["username"].as_str());
        let email = user
            .and_then(|u| u["email"].as_str())
            .or_else(|| data["email"].as_str());
        if let Some(email) = email {
            ensure!(
                email.eq_ignore_ascii_case(&creds.email),
                "Authentication account mismatch"
            );
        }
        ensure!(
            accepted || email.is_some() || username.is_some_and(|s| !s.is_empty()),
            "Unverified authentication response"
        );
        creds.username = username
            .filter(|s| !s.contains(&creds.token) && !s.chars().any(char::is_control))
            .map(str::to_owned);
        return Ok(creds);
    }
    bail!("No supported authentication endpoint (404)")
}

pub(crate) fn login_and_save(server: &str, email: String, token: String) -> Result<Credentials> {
    ensure!(
        !token.is_empty(),
        "No personal access token received. Paste the token at the hidden prompt, then press Enter."
    );
    ensure!(
        !token.chars().any(char::is_whitespace),
        "Invalid token: paste only the personal access token, without spaces or line breaks."
    );
    let creds = verify(Credentials {
        server: server.trim_end_matches('/').into(),
        email,
        token,
        username: None,
    })?;
    profiles::save(&creds)?;
    Ok(creds)
}

pub fn login(server: Option<String>, email: Option<String>, token_stdin: bool) -> Result<()> {
    if !token_stdin && let Some(creds) = profiles::environment()? {
        if let Some(server) = server {
            creds.destination(&server)?;
        }
        ensure!(
            email.is_none_or(|e| e == creds.email),
            "Account differs from RUSTY_EMAIL"
        );
        let creds = verify(creds)?;
        println!(
            "Verified {} using environment credentials (not saved).",
            creds.email
        );
        return Ok(());
    }
    let implicit_server = server.is_none();
    let server = server.unwrap_or_else(default_server);
    let url = authenticated_url(&server)?;
    if implicit_server && !token_stdin {
        eprintln!("Server: {}", url.origin().ascii_serialization());
    }
    let email = match email.or_else(|| env::var("RUSTY_EMAIL").ok()) {
        Some(email) => email,
        None if token_stdin => bail!("--token-stdin requires --email or RUSTY_EMAIL"),
        None => {
            eprint!("Email: ");
            io::stderr().flush()?;
            let mut email = String::new();
            io::stdin().read_line(&mut email)?;
            email.trim().to_owned()
        }
    };
    ensure!(!email.is_empty(), "Email cannot be empty");
    let creds = login_and_save(&server, email, token_input()?)?;
    println!("Logged in as {} on {}", creds.email, creds.server);
    Ok(())
}

pub(crate) fn verified(server: Option<&str>, account: Option<&str>) -> Result<Credentials> {
    verify(
        profiles::select(server, account)?
            .context("No matching account. Run `rusty login` first.")?,
    )
}

pub fn whoami(server: Option<&str>, account: Option<&str>, json: bool) -> Result<()> {
    let creds = match verified(server, account) {
        Ok(c) => c,
        Err(e) => {
            if json {
                println!("{}", json!({"verified":false}));
            }
            return Err(e);
        }
    };
    if json {
        println!(
            "{}",
            json!({"verified":true,"email":creds.email,"username":creds.username,"server":creds.server})
        );
    } else {
        println!("Logged in as: {}", creds.email);
        if let Some(username) = creds.username {
            println!("Username: {username}");
        }
        println!("Server: {}", creds.server);
    }
    Ok(())
}
