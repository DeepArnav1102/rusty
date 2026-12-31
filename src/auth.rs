use anyhow::{Context, Result};
use reqwest::{
    Method, Url,
    blocking::{Client, RequestBuilder},
};
use serde::{Deserialize, Serialize};
mod profiles;
mod session;
pub(crate) use profiles::{load_credentials, logout, require_auth};
pub(crate) use session::{login, login_and_save, verified, whoami};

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
