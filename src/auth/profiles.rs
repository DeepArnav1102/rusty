use super::{Credentials, authenticated_url};
use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

// Most recent login last. Removing an account restores the previous selection.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Store {
    profiles: Vec<Credentials>,
}

fn directory() -> Result<PathBuf> {
    let dir = dirs::home_dir()
        .context("Cannot determine home directory")?
        .join(".rusty");
    ensure!(
        !dir.is_symlink(),
        "Refusing symlinked credentials directory"
    );
    Ok(dir)
}

fn origin(raw: &str) -> Result<String> {
    Ok(authenticated_url(raw)?.origin().ascii_serialization())
}

impl Credentials {
    pub(super) fn validate(&self) -> Result<()> {
        authenticated_url(&self.server)?;
        for (label, value) in [("email", &self.email), ("token", &self.token)] {
            ensure!(
                !value.is_empty()
                    && !value.chars().any(char::is_whitespace)
                    && reqwest::header::HeaderValue::from_str(value).is_ok(),
                "Invalid {label}"
            );
        }
        Ok(())
    }
}

fn read(dir: &Path) -> Result<Store> {
    let path = crate::path_check::safe_join(dir, "credentials.json")?;
    if !path.try_exists()? {
        return Ok(Store::default());
    }
    ensure!(path.is_file(), "Expected a regular credentials file");
    let bytes = fs::read(path)?;
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(Store::default());
    }
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Format {
        Current(Store),
        Legacy(Credentials),
    }
    let store = match serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("Invalid credentials file"))?
    {
        Format::Current(store) => store,
        Format::Legacy(creds) => Store {
            profiles: vec![creds],
        },
    };
    for profile in &store.profiles {
        profile.validate()?;
    }
    Ok(store)
}

fn update(change: impl FnOnce(&mut Vec<Credentials>) -> Result<()>) -> Result<()> {
    let dir = directory()?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&dir)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(crate::path_check::safe_join(&dir, "credentials.lock")?)?;
    fs2::FileExt::lock_exclusive(&lock)?;
    let path = crate::path_check::safe_join(&dir, "credentials.json")?;
    let mut store = read(&dir)?;
    change(&mut store.profiles)?;
    if store.profiles.is_empty() {
        if path.try_exists()? {
            fs::remove_file(path)?;
        }
    } else {
        let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            temp.as_file()
                .set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        serde_json::to_writer_pretty(&mut temp, &store)?;
        temp.as_file().sync_all()?;
        temp.persist(path)?;
    }
    crate::state::index::fsync_dir_best_effort(&dir);
    Ok(())
}

pub(super) fn save(creds: &Credentials) -> Result<()> {
    let key = origin(&creds.server)?;
    update(|profiles| {
        profiles
            .retain(|c| c.email != creds.email || origin(&c.server).as_ref().ok() != Some(&key));
        profiles.push(creds.clone());
        Ok(())
    })
}

pub(super) fn environment() -> Result<Option<Credentials>> {
    if env::var_os("RUSTY_TOKEN").is_none() {
        return Ok(None);
    }
    let creds = Credentials {
        server: env::var("RUSTY_SERVER").context("RUSTY_TOKEN requires RUSTY_SERVER")?,
        email: env::var("RUSTY_EMAIL").context("RUSTY_TOKEN requires RUSTY_EMAIL")?,
        token: env::var("RUSTY_TOKEN").context("Invalid RUSTY_TOKEN")?,
        username: None,
    };
    creds.validate()?;
    Ok(Some(creds))
}

pub(super) fn select(server: Option<&str>, account: Option<&str>) -> Result<Option<Credentials>> {
    let key = server.map(origin).transpose()?;
    let matches = |c: &Credentials| {
        account.is_none_or(|email| email == c.email)
            && key
                .as_ref()
                .is_none_or(|k| origin(&c.server).as_ref().ok() == Some(k))
    };
    if let Some(creds) = environment()?.filter(&matches) {
        return Ok(Some(creds));
    }
    Ok(read(&directory()?)?
        .profiles
        .into_iter()
        .rev()
        .find(matches))
}

pub fn load_credentials() -> Result<Option<Credentials>> {
    select(None, None)
}

pub fn require_auth(remote: &str) -> Result<Credentials> {
    let creds = select(Some(remote), None)?.context(
        "Authentication required: remote does not match a logged-in server. Run `rusty login` for this server.",
    )?;
    creds.destination(remote)?;
    Ok(creds)
}

pub fn logout(server: Option<&str>, account: Option<&str>, all: bool) -> Result<()> {
    let key = server.map(origin).transpose()?;
    let mut removed = 0;
    update(|profiles| {
        let before = profiles.len();
        if all {
            profiles.clear();
        } else if let Some(key) = &key {
            profiles.retain(|c| {
                !(origin(&c.server).as_ref().ok() == Some(key)
                    && account.is_none_or(|a| a == c.email))
            });
        } else if let Some(i) = profiles
            .iter()
            .rposition(|c| account.is_none_or(|a| a == c.email))
        {
            profiles.remove(i);
        }
        removed = before - profiles.len();
        ensure!(
            removed > 0 || (server.is_none() && account.is_none()),
            "No matching saved account"
        );
        Ok(())
    })?;
    println!("Removed {removed} saved account(s).");
    if env::var_os("RUSTY_TOKEN").is_some() {
        println!("Environment credentials remain active until RUSTY_TOKEN is unset.");
    }
    Ok(())
}
