//! Tags use a separate create-only endpoint. Never encode them as branches
//! on older servers: that would lose annotations and pollute branch listings.
use super::{Tag, local_tags};
use crate::{
    auth,
    repository::{check_ref_name, write_lock},
    state::transaction::Transaction,
};
use anyhow::{Context, Result, ensure};
use reqwest::Method;
use std::{collections::BTreeMap, path::Path};

#[derive(serde::Serialize, serde::Deserialize)]
struct NamedTag {
    name: String,
    #[serde(flatten)]
    tag: Tag,
}
#[derive(serde::Serialize, serde::Deserialize)]
struct Advertisement {
    tags: Vec<NamedTag>,
}

struct Remote {
    client: auth::RemoteClient,
    origin: String,
    url: String,
    tags: BTreeMap<String, Tag>,
}

impl Remote {
    fn read(p: &Path, name: &str) -> Result<Self> {
        let origin = crate::remote::get_remote(p, name)?;
        let client = auth::require_auth(&origin)?.connect()?;
        let url = format!("{}/tags", origin.trim_end_matches('/'));
        let response = client.request(Method::GET, &url, 30)?.send()?;
        if !response.status().is_success() {
            return Err(client.http_error(&response, "Cannot list remote tags"));
        }
        let data: Advertisement = response.json().context("Invalid remote tag list")?;
        let mut tags = BTreeMap::new();
        for NamedTag { name, tag } in data.tags {
            check_ref_name(&name).context("Invalid remote tag ref")?;
            crate::path_check::validate_object_hash(&tag.target)?;
            ensure!(
                tag.annotation
                    .as_ref()
                    .is_none_or(|note| !note.message.trim().is_empty()),
                "Empty tag message for {name}"
            );
            ensure!(tags.insert(name, tag).is_none(), "Duplicate remote tag");
        }
        Ok(Self {
            client,
            origin,
            url,
            tags,
        })
    }
}

fn validate(local: &BTreeMap<String, Tag>, remote: &BTreeMap<String, Tag>) -> Result<()> {
    for name in local.keys().chain(remote.keys()) {
        if let (Some(a), Some(b)) = (local.get(name), remote.get(name)) {
            ensure!(a == b, "Conflicting tag '{name}'; refusing to replace it");
        }
        for (i, _) in name.match_indices('/') {
            ensure!(
                !local.contains_key(&name[..i]) && !remote.contains_key(&name[..i]),
                "Conflicting tag paths at '{name}'"
            );
        }
    }
    Ok(())
}

pub(crate) fn push(p: &Path, name: &str, dry_run: bool) -> Result<()> {
    let _lock = write_lock(p)?;
    let local = local_tags(p)?;
    let remote = Remote::read(p, name)?;
    validate(&local, &remote.tags)?;
    let tags: Vec<_> = local
        .into_iter()
        .filter(|(name, _)| !remote.tags.contains_key(name))
        .map(|(name, tag)| NamedTag { name, tag })
        .collect();
    if tags.is_empty() {
        println!("Tags are up to date");
        return Ok(());
    }
    if dry_run {
        for tag in &tags {
            println!("Would publish tag {} to {name}", tag.name);
        }
        return Ok(());
    }
    crate::push::upload_reachable(
        p,
        &remote.origin,
        &remote.client,
        tags.iter().map(|t| t.tag.target.as_str()),
        remote.tags.values().map(|t| t.target.as_str()).collect(),
    )?;
    let count = tags.len();
    let response = remote
        .client
        .request(Method::POST, &remote.url, 30)?
        .json(&Advertisement { tags })
        .send()
        .context("Tag publication outcome unknown; fetch --tags before retrying")?;
    if !response.status().is_success() {
        return Err(remote
            .client
            .http_error(&response, "Remote rejected tag creation"));
    }
    println!("Published {count} tag(s)");
    Ok(())
}

pub(crate) fn fetch_locked(
    p: &Path,
    name: &str,
    dry_run: bool,
    _lock: &crate::state::lock::RepoLock,
) -> Result<()> {
    let local = local_tags(p)?;
    let remote = Remote::read(p, name)?;
    validate(&local, &remote.tags)?;
    if dry_run {
        for tag in remote.tags.keys().filter(|tag| !local.contains_key(*tag)) {
            println!("Would fetch tag {tag}");
        }
        return Ok(());
    }
    let mut tx = Transaction::new(p, "fetch tags");
    crate::fetch::download(
        p,
        &remote.origin,
        &remote.client,
        remote.tags.values().map(|t| &t.target),
        None,
        false,
        &mut tx,
    )?;
    let mut count = 0;
    for (name, tag) in remote.tags {
        if !local.contains_key(&name) {
            tx.metadata(&format!("refs/tags/{name}"), tag.bytes()?);
            count += 1;
        }
    }
    tx.commit()?;
    println!("Fetched {count} tag(s)");
    Ok(())
}
