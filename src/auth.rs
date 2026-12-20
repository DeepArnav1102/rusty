use anyhow::{Context, Result};
use reqwest::{
    Method, Url,
    blocking::{Client, RequestBuilder},
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;

const DEFAULT_SERVER: &str = "http://localhost:3000";

fn authenticated_url(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).context("Invalid server URL")?;
    let host = url.host_str().context("Missing server host")?;
    let loopback = host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
        anyhow::bail!("Authentication requires HTTPS except on localhost or loopback addresses");
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        anyhow::bail!("Authenticated server URLs cannot contain credentials, queries or fragments");
    }
    Ok(url)
}

fn client(url: &Url, timeout_secs: u64) -> Result<Client> {
    let mut builder = Client::builder()
        .timeout(std::time::Duration::from_secs(timeout_secs))
        .redirect(reqwest::redirect::Policy::none());
    if url.scheme() == "http" {
        // Local development credentials must not travel through an HTTP proxy.
        builder = builder.no_proxy();
    }
    Ok(builder.build()?)
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Credentials {
    pub email: String,
    pub token: String,
    pub server: String,
    #[serde(default)]
    pub username: Option<String>,
}

impl Credentials {
    fn destination(&self, raw: &str) -> Result<Url> {
        let url = authenticated_url(raw)?;
        if authenticated_url(&self.server)?.origin() != url.origin() {
            anyhow::bail!(
                "Remote origin does not match the authenticated server. Run `rusty login` for this server."
            );
        }
        Ok(url)
    }

    pub fn request(&self, method: Method, raw: &str, timeout_secs: u64) -> Result<RequestBuilder> {
        let url = self.destination(raw)?;
        let mut token = reqwest::header::HeaderValue::from_str(&self.token)?;
        token.set_sensitive(true);
        Ok(client(&url, timeout_secs)?
            .request(method, url)
            .bearer_auth(&self.token)
            .header("X-Rusty-Email", &self.email)
            .header("X-Rusty-Token", token))
    }
}

fn credentials_path() -> Result<PathBuf> {
    let home = dirs::home_dir().context("Cannot determine home directory")?;
    let rusty_home = home.join(".rusty");
    fs::create_dir_all(&rusty_home)?;
    Ok(rusty_home.join("credentials.json"))
}

pub fn load_credentials() -> Result<Option<Credentials>> {
    let path = credentials_path()?;

    if !path.exists() {
        return Ok(None);
    }

    let data = fs::read_to_string(&path)?;

    if data.trim().is_empty() {
        return Ok(None);
    }

    let creds: Credentials = serde_json::from_str(&data)
        .context("Corrupted credentials file. Run `rusty login` to re-authenticate.")?;

    Ok(Some(creds))
}

fn save_credentials(creds: &Credentials) -> Result<()> {
    let path = credentials_path()?;
    let data = serde_json::to_string_pretty(creds)?;
    fs::write(&path, data)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }

    Ok(())
}

fn remove_credentials() -> Result<()> {
    let path = credentials_path()?;
    if path.exists() {
        fs::remove_file(&path)?;
    }
    Ok(())
}

pub fn login(server_url_opt: Option<&str>) -> Result<()> {
    let server_url = server_url_opt
        .unwrap_or(DEFAULT_SERVER)
        .trim_end_matches('/');
    let server = authenticated_url(server_url)?;

    println!("\n🔑 Rusty VCS Authentication");
    println!("  Connect CLI to your Git Version Control account.");
    println!("  (You can generate a Security Token / PAT in your website Profile Settings)\n");

    print!("Enter your email: ");
    io::stdout().flush()?;
    let mut email = String::new();
    io::stdin().read_line(&mut email)?;
    let email = email.trim().to_string();

    if email.is_empty() {
        anyhow::bail!("Email cannot be empty");
    }

    print!("Enter security token (PAT): ");
    io::stdout().flush()?;
    let mut token = String::new();
    io::stdin().read_line(&mut token)?;
    let token = token.trim().to_string();

    if token.is_empty() {
        anyhow::bail!("Security token cannot be empty");
    }

    println!("\nVerifying credentials with {}...", server_url);

    let client = client(&server, 30)?;
    let login_url = format!("{}/api/v1/auth/cli/login", server_url);

    let mut response = client
        .post(&login_url)
        .json(&serde_json::json!({
            "email": email,
            "pat": token
        }))
        .send();

    // If 404, try fallback endpoint /api/v1/auth/cli-login
    if let Ok(ref res) = response {
        if res.status() == reqwest::StatusCode::NOT_FOUND {
            let alt_cli_url = format!("{}/api/v1/auth/cli-login", server_url);
            if let Ok(alt_res) = client
                .post(&alt_cli_url)
                .json(&serde_json::json!({
                    "email": email,
                    "pat": token
                }))
                .send()
            {
                response = Ok(alt_res);
            }
        }
    }

    let (is_success, body_text, username) = match response {
        Ok(res) => {
            let status = res.status();
            let text = res.text().unwrap_or_default();
            if status.is_success() {
                let parsed: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
                let username = parsed["data"]["user"]["username"]
                    .as_str()
                    .map(|s| s.to_string());
                (true, text, username)
            } else {
                let err_msg = if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&text) {
                    if let Some(msg) = parsed["message"].as_str() {
                        msg.to_string()
                    } else {
                        text
                    }
                } else {
                    text
                };
                (false, err_msg, None)
            }
        }
        Err(err) => {
            // Try fallback URL /auth/verify-token in case running on custom server
            let alt_url = format!("{}/auth/verify-token", server_url);
            match client
                .post(&alt_url)
                .json(&serde_json::json!({ "email": email, "token": token }))
                .send()
            {
                Ok(res) if res.status().is_success() => (true, "OK".to_string(), None),
                _ => anyhow::bail!("Failed to connect to server at {}: {}", server_url, err),
            }
        }
    };

    if !is_success {
        anyhow::bail!("Authentication failed: {}", body_text);
    }

    let creds = Credentials {
        email: email.clone(),
        token,
        server: server.origin().ascii_serialization(),
        username,
    };
    save_credentials(&creds)?;

    println!("✓ Successfully logged in as {}", email);
    if let Some(ref u) = creds.username {
        println!("  Username:    {}", u);
    }
    println!("  Server:      {}", server_url);
    println!("  Credentials: ~/.rusty/credentials.json\n");

    Ok(())
}

pub fn logout() -> Result<()> {
    let creds = load_credentials()?;
    remove_credentials()?;

    match creds {
        Some(c) => println!("Logged out. Removed credentials for {}.", c.email),
        None => println!("No credentials found. Already logged out."),
    }

    Ok(())
}

pub fn require_auth(origin: &str) -> Result<Credentials> {
    let creds = load_credentials()?.ok_or_else(|| {
        anyhow::anyhow!("Authentication required. Run `rusty login` to authenticate.")
    })?;
    creds.destination(origin)?;
    Ok(creds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_are_scoped_to_normalized_origin() {
        let creds = Credentials {
            email: "test@example.org".into(),
            token: "local-test".into(),
            server: "https://EXAMPLE.org:443/login".into(),
            username: None,
        };
        let request = creds
            .request(Method::GET, "https://example.org/repos/a", 30)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(request.headers()["X-Rusty-Token"], "local-test");
        for url in [
            "https://example.org:8443",
            "https://example.org.other",
            "http://example.org",
            "https://other@example.org",
            "http://127.0.0.1",
            "https://example.org?x",
        ] {
            assert!(creds.request(Method::GET, url, 30).is_err(), "{url}");
        }
    }

    #[test]
    fn plaintext_login_is_limited_to_loopback() {
        for host in ["localhost", "127.0.0.1", "[::1]"] {
            authenticated_url(&format!("http://{host}:3000")).unwrap();
        }
        for url in [
            "http://localhost.example",
            "http://10.0.0.1",
            "ftp://localhost",
        ] {
            assert!(authenticated_url(url).is_err());
        }
    }
}
