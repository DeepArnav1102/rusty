use anyhow::{Context, Result};
use reqwest::{
    Method, Url,
    blocking::{Client, RequestBuilder},
};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;

const DEFAULT_SERVER: &str = "http://localhost:3000";

pub(crate) fn authenticated_url(raw: &str) -> Result<Url> {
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

#[derive(Serialize, Deserialize, Clone)]
pub struct Credentials {
    pub email: String,
    pub token: String,
    pub server: String,
    #[serde(default)]
    pub username: Option<String>,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("email", &self.email)
            .field("token", &"[REDACTED]")
            .field("server", &self.server)
            .field("username", &self.username)
            .finish()
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct StoredCredentials {
    #[serde(flatten)]
    active: Credentials,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    servers: std::collections::BTreeMap<String, Credentials>,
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

    pub fn connect(self) -> Result<RemoteClient> {
        let http = client(&authenticated_url(&self.server)?, 60)?;
        Ok(RemoteClient {
            credentials: self,
            http,
            unsupported: Default::default(),
        })
    }
}

/// One authenticated connection pool and capability cache per sync operation.
pub struct RemoteClient {
    credentials: Credentials,
    http: Client,
    unsupported: std::cell::RefCell<std::collections::HashSet<&'static str>>,
}

impl RemoteClient {
    pub fn request(&self, method: Method, raw: &str, timeout_secs: u64) -> Result<RequestBuilder> {
        let creds = &self.credentials;
        let url = creds.destination(raw)?;
        let mut token = reqwest::header::HeaderValue::from_str(&creds.token)?;
        token.set_sensitive(true);
        Ok(self
            .http
            .request(method, url)
            .timeout(std::time::Duration::from_secs(timeout_secs))
            .bearer_auth(&creds.token)
            .header("X-Rusty-Email", &creds.email)
            .header("X-Rusty-Token", token))
    }

    pub fn batch(
        &self,
        origin: &str,
        endpoint: &'static str,
        body: &impl Serialize,
    ) -> Result<Option<reqwest::blocking::Response>> {
        if self.unsupported.borrow().contains(endpoint) {
            return Ok(None);
        }
        let url = format!("{}/objects/{endpoint}", origin.trim_end_matches('/'));
        let timeout = if endpoint == "batch-check" { 30 } else { 60 };
        let response = self
            .request(Method::POST, &url, timeout)?
            .json(body)
            .send()
            .with_context(|| format!("Could not reach remote {endpoint}"))?;
        match response.status().as_u16() {
            404 | 405 | 501 => {
                self.unsupported.borrow_mut().insert(endpoint);
                Ok(None)
            }
            200..=299 => Ok(Some(response)),
            status => anyhow::bail!("Remote {endpoint} failed ({status})"),
        }
    }
}

fn credentials_path() -> Result<PathBuf> {
    let home = dirs::home_dir().context("Cannot determine home directory")?;
    let rusty_home = home.join(".rusty");
    fs::create_dir_all(&rusty_home)?;
    Ok(rusty_home.join("credentials.json"))
}

fn load_store() -> Result<Option<StoredCredentials>> {
    let path = credentials_path()?;

    if !path.exists() {
        return Ok(None);
    }

    let data = fs::read_to_string(&path)?;

    if data.trim().is_empty() {
        return Ok(None);
    }

    let mut store: StoredCredentials = serde_json::from_str(&data)
        .context("Corrupted credentials file. Run `rusty login` to re-authenticate.")?;
    if store.servers.is_empty()
        && let Ok(url) = authenticated_url(&store.active.server)
    {
        store
            .servers
            .insert(url.origin().ascii_serialization(), store.active.clone());
    }
    Ok(Some(store))
}

pub fn load_credentials() -> Result<Option<Credentials>> {
    Ok(load_store()?.map(|store| store.active))
}

pub fn load_all_credentials() -> Result<Vec<Credentials>> {
    let Some(store) = load_store()? else {
        return Ok(Vec::new());
    };
    let mut list = vec![store.active.clone()];
    let active_origin = authenticated_url(&store.active.server)
        .ok()
        .map(|u| u.origin().ascii_serialization());
    for (origin, creds) in store.servers {
        if active_origin.as_deref() != Some(origin.as_str()) {
            list.push(creds);
        }
    }
    Ok(list)
}

fn save_store(store: &StoredCredentials) -> Result<()> {
    let path = credentials_path()?;
    let parent = path.parent().context("Invalid credentials path")?;
    let data = serde_json::to_string_pretty(store)?;

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp_path = parent.join(format!(".credentials.{}.{}.tmp", std::process::id(), nanos));

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut file = options.open(&temp_path)?;
    let write_res = (|| -> Result<()> {
        file.write_all(data.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);

    if let Err(err) = write_res {
        let _ = fs::remove_file(&temp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&temp_path, &path) {
        let _ = fs::remove_file(&temp_path);
        return Err(err.into());
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }

    Ok(())
}

fn save_credentials(creds: &Credentials) -> Result<()> {
    let origin_key = authenticated_url(&creds.server)?
        .origin()
        .ascii_serialization();
    let mut servers = load_store()?.map(|s| s.servers).unwrap_or_default();
    servers.insert(origin_key, creds.clone());
    save_store(&StoredCredentials {
        active: creds.clone(),
        servers,
    })
}

#[cfg(unix)]
struct EchoGuard {
    fd: libc::c_int,
    saved: libc::termios,
}

#[cfg(unix)]
impl EchoGuard {
    fn disable_if_tty() -> Option<Self> {
        use std::os::unix::io::AsRawFd;
        let stdin = io::stdin();
        if !stdin.is_terminal() {
            return None;
        }
        let fd = stdin.as_raw_fd();
        let mut termios = std::mem::MaybeUninit::<libc::termios>::uninit();
        if unsafe { libc::tcgetattr(fd, termios.as_mut_ptr()) } != 0 {
            return None;
        }
        let saved = unsafe { termios.assume_init() };
        let mut hidden = saved;
        hidden.c_lflag &= !libc::ECHO;
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &hidden) } != 0 {
            return None;
        }
        Some(Self { fd, saved })
    }
}

#[cfg(unix)]
impl Drop for EchoGuard {
    fn drop(&mut self) {
        unsafe {
            libc::tcsetattr(self.fd, libc::TCSANOW, &self.saved);
        }
    }
}

fn read_secret_line() -> Result<String> {
    #[cfg(unix)]
    let _guard = EchoGuard::disable_if_tty();
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    #[cfg(unix)]
    if _guard.is_some() {
        println!();
    }
    Ok(input.trim().to_string())
}

fn remove_credentials() -> Result<()> {
    let path = credentials_path()?;
    if path.exists() {
        fs::remove_file(&path)?;
    }
    Ok(())
}

/// Authenticate `email` + `token` against `server_url_opt` (or the default
/// local server) and persist credentials atomically with `0o600` permissions.
pub(crate) fn authenticate_and_save(
    server_url_opt: Option<&str>,
    email: &str,
    token: &str,
) -> Result<Credentials> {
    let email = email.trim();
    if email.is_empty() {
        anyhow::bail!("Email cannot be empty");
    }
    let token = token.trim();
    if token.is_empty() {
        anyhow::bail!("Security token cannot be empty");
    }

    let server_url = server_url_opt
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_SERVER)
        .trim_end_matches('/');
    let server = authenticated_url(server_url)?;

    let client = client(&server, 30)?;
    let login_endpoints = [
        (
            format!("{}/api/v1/auth/cli/login", server_url),
            serde_json::json!({ "email": email, "pat": token }),
        ),
        (
            format!("{}/api/v1/auth/cli-login", server_url),
            serde_json::json!({ "email": email, "pat": token }),
        ),
        (
            format!("{}/auth/verify-token", server_url),
            serde_json::json!({ "email": email, "token": token }),
        ),
    ];

    let mut last_response = None;
    for (endpoint, payload) in &login_endpoints {
        let res = client
            .post(endpoint)
            .json(payload)
            .send()
            .with_context(|| format!("Failed to connect to server at {}", server_url))?;
        let status = res.status();
        let text = res.text().unwrap_or_default();
        if status == reqwest::StatusCode::NOT_FOUND {
            last_response = Some((status, text));
            continue;
        }
        last_response = Some((status, text));
        break;
    }

    let (is_success, body_text, username) = match last_response {
        Some((status, text)) if status.is_success() => {
            let parsed: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
            let username = parsed["data"]["user"]["username"]
                .as_str()
                .map(|s| s.to_string());
            (true, text, username)
        }
        Some((_, text)) => {
            let err_msg = if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&text) {
                parsed["message"]
                    .as_str()
                    .map(|s| s.to_string())
                    .unwrap_or(text)
            } else {
                text
            };
            (false, err_msg, None)
        }
        None => (
            false,
            "No authentication endpoint responded".to_string(),
            None,
        ),
    };

    if !is_success {
        anyhow::bail!("Authentication failed: {}", body_text);
    }

    let creds = Credentials {
        email: email.to_string(),
        token: token.to_string(),
        server: server.origin().ascii_serialization(),
        username,
    };
    save_credentials(&creds)?;
    Ok(creds)
}

#[allow(dead_code)]
pub fn login(server_url_opt: Option<&str>) -> Result<()> {
    login_with_options(server_url_opt, None, false)
}

pub fn login_with_options(
    server_url_opt: Option<&str>,
    email_opt: Option<&str>,
    token_stdin: bool,
) -> Result<()> {
    let server_url = server_url_opt
        .unwrap_or(DEFAULT_SERVER)
        .trim_end_matches('/');

    let env_token = std::env::var("RUSTY_TOKEN")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let (email, token) = if token_stdin {
        let email = match email_opt {
            Some(e) => e.trim().to_string(),
            None => anyhow::bail!("--email is required when using --token-stdin"),
        };
        let mut raw_token = String::new();
        io::stdin().read_line(&mut raw_token)?;
        (email, raw_token.trim().to_string())
    } else if let (Some(email_val), Some(token_val)) = (email_opt, env_token) {
        (email_val.trim().to_string(), token_val)
    } else {
        println!("\n🔑 Rusty VCS Authentication");
        println!("  Connect CLI to your Git Version Control account.");
        println!("  (You can generate a Security Token / PAT in your website Profile Settings)\n");

        let email = match email_opt {
            Some(e) => e.trim().to_string(),
            None => {
                print!("Enter your email: ");
                io::stdout().flush()?;
                let mut input = String::new();
                io::stdin().read_line(&mut input)?;
                input.trim().to_string()
            }
        };

        let token = match std::env::var("RUSTY_TOKEN")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            Some(t) => t,
            None => {
                print!("Enter security token (PAT): ");
                io::stdout().flush()?;
                read_secret_line()?
            }
        };
        (email, token)
    };

    println!("\nVerifying credentials with {}...", server_url);

    let creds = authenticate_and_save(server_url_opt, &email, &token)?;

    println!("✓ Successfully logged in as {}", creds.email);
    if let Some(ref u) = creds.username {
        println!("  Username:    {}", u);
    }
    println!("  Server:      {}", server_url);
    println!("  Credentials: ~/.rusty/credentials.json\n");

    Ok(())
}

#[allow(dead_code)]
pub fn logout() -> Result<()> {
    logout_with_options(None, true)
}

pub fn logout_with_options(server_opt: Option<&str>, all: bool) -> Result<()> {
    if !all && let Some(raw_server) = server_opt {
        let origin_key = authenticated_url(raw_server.trim())?
            .origin()
            .ascii_serialization();
        let Some(mut store) = load_store()? else {
            println!("No credentials found. Already logged out.");
            return Ok(());
        };
        let Some(removed) = store.servers.remove(&origin_key) else {
            println!("No credentials stored for {}.", origin_key);
            return Ok(());
        };
        if store.servers.is_empty() {
            remove_credentials()?;
        } else {
            let active_origin = authenticated_url(&store.active.server)
                .ok()
                .map(|u| u.origin().ascii_serialization());
            if active_origin.as_deref() == Some(origin_key.as_str())
                && let Some((_, next)) = store.servers.iter().next()
            {
                store.active = next.clone();
            }
            save_store(&store)?;
        }
        println!("Logged out from {} ({}).", origin_key, removed.email);
        return Ok(());
    }

    let creds = load_credentials()?;
    remove_credentials()?;

    match creds {
        Some(c) => println!("Logged out. Removed credentials for {}.", c.email),
        None => println!("No credentials found. Already logged out."),
    }

    Ok(())
}

pub fn require_auth(origin: &str) -> Result<Credentials> {
    let store = load_store()?.ok_or_else(|| {
        anyhow::anyhow!("Authentication required. Run `rusty login` to authenticate.")
    })?;
    let origin_key = authenticated_url(origin)?.origin().ascii_serialization();
    if let Some(creds) = store.servers.get(&origin_key) {
        creds.destination(origin)?;
        return Ok(creds.clone());
    }
    store.active.destination(origin)?;
    Ok(store.active)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_debug_redacts_token() {
        let creds = Credentials {
            email: "alice@example.org".into(),
            token: "super-secret-pat-123".into(),
            server: "https://example.org".into(),
            username: Some("alice".into()),
        };
        let rendered = format!("{creds:?}");
        assert!(rendered.contains("[REDACTED]"));
        assert!(!rendered.contains("super-secret-pat-123"));
    }

    #[test]
    fn credentials_are_scoped_to_normalized_origin() {
        let creds = Credentials {
            email: "test@example.org".into(),
            token: "local-test".into(),
            server: "https://EXAMPLE.org:443/login".into(),
            username: None,
        };
        let creds = creds.connect().unwrap();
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
