use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::Value;
use ureq::{Agent, Body, http::Response};

use super::{Error, LIMIT, Model};

fn endpoint(route: &str) -> String {
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 11434);
    #[cfg(test)]
    let address = SocketAddrV4::new(*address.ip(), tests::port());
    format!("http://{address}/api/{route}")
}

fn local() -> Agent {
    Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(6)))
        .build()
        .into()
}

fn checked(response: Result<Response<Body>, ureq::Error>) -> Result<Response<Body>, Error> {
    let response = response.map_err(|error| match error {
        ureq::Error::Timeout(_) => Error::Timeout,
        _ => Error::Offline,
    })?;
    if response.status() != 200 {
        return Err(Error::Invalid);
    }
    Ok(response)
}

fn read(agent: &Agent, url: &str) -> Result<Value, Error> {
    let bytes = checked(agent.get(url).call())?
        .body_mut()
        .with_config()
        .limit(LIMIT)
        .read_to_vec()
        .map_err(|_| Error::Invalid)?;
    serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)
}

pub(super) fn list(stop: &AtomicBool) -> Result<Vec<Model>, Error> {
    let agent = local();
    let tags = read(&agent, &endpoint("tags"))?;
    super::active(stop)?;
    let running = read(&agent, &endpoint("ps"))?;
    models(&tags, &running)
}

pub(super) fn delete(model: &Model) -> Result<(), Error> {
    let body = serde_json::json!({"model": model.name}).to_string();
    checked(
        local()
            .delete(endpoint("delete"))
            .header("Content-Type", "application/json")
            .force_send_body()
            .send(body.as_str()),
    )?;
    Ok(())
}

fn identity(value: &Value) -> Result<(&str, &str), Error> {
    let name = value["name"].as_str().ok_or(Error::Invalid)?;
    let digest = value["digest"].as_str().ok_or(Error::Invalid)?;
    if name.len() > 255
        || name
            .rsplit('/')
            .next()
            .is_none_or(|last| last.matches(':').count() > 1)
        || !name.split(['/', ':']).all(|part| {
            part.as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        })
        || digest.len() != 64
        || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(Error::Invalid);
    }
    Ok((name, digest))
}

fn model_key(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    lower.strip_suffix(":latest").unwrap_or(&lower).to_owned()
}

pub(super) fn models(tags: &Value, running: &Value) -> Result<Vec<Model>, Error> {
    let mut names = HashSet::new();
    let mut loaded = HashSet::new();
    let mut active = HashSet::new();
    for entry in running["models"].as_array().ok_or(Error::Invalid)? {
        let (name, digest) = identity(entry)?;
        active.insert(model_key(name));
        loaded.insert(digest.to_ascii_lowercase());
    }
    let mut models = Vec::new();
    for entry in tags["models"].as_array().ok_or(Error::Invalid)? {
        if !entry["remote_model"].is_null() || !entry["remote_host"].is_null() {
            continue;
        }
        let (name, digest) = identity(entry)?;
        let key = model_key(name);
        let running = active.contains(&key) || loaded.contains(&digest.to_ascii_lowercase());
        if !names.insert(key) {
            return Err(Error::Invalid);
        }
        models.push(Model {
            name: name.to_owned(),
            digest: digest.to_owned(),
            size: entry["size"].as_u64().ok_or(Error::Invalid)?,
            loaded: running,
        });
    }
    Ok(models)
}

#[cfg(test)]
mod tests;
