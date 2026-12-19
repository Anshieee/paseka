//! The rights a package's manifest may ask for (ADR-0177 sections 3 and 4) and its `[connector]`
//! (section 5), checked when it loads.

use paseka_contracts::generated::c12::Manifest;
use paseka_stash::connectors::{CONNECTORS, Check, Connector};

use crate::connectors::broker::labels;

/// The grammar of a `rights.network` entry, named in each refusal.
const NETWORK: &str =
    "host:port, *.domain:port with a domain of at least two labels, or *:443 for an own plugin";

/// Checks the rights of `manifest`; `own` admits what only an own plugin may ask for.
///
/// # Errors
/// One line naming the first entry that breaks its rule.
pub(super) fn check(manifest: &Manifest, own: bool) -> Result<(), String> {
    let rights = manifest.rights.as_ref();
    let network = rights
        .and_then(|r| r.network.as_deref())
        .unwrap_or_default();
    network
        .iter()
        .try_for_each(|entry| network_entry(entry, own))?;
    let operations = rights
        .and_then(|r| r.operations.as_deref())
        .unwrap_or_default();
    grant_of(operations)?;
    let declared = manifest
        .connector
        .as_ref()
        .map(|c| c.secrets.as_slice())
        .unwrap_or_default();
    let secrets = rights
        .and_then(|r| r.secrets.as_deref())
        .unwrap_or_default();
    match secrets
        .iter()
        .find(|s| !declared.contains(*s) && built_in(s.as_str()).is_none())
    {
        Some(name) => Err(format!(
            "secret {name} is declared by no connector; list it in the package's [connector] \
             secrets or use a built-in connector's secret"
        )),
        None => Ok(()),
    }
}

/// Checks `manifest`'s `[connector]` against C12's patterns, which serde does not apply, and
/// refuses a secret of a built-in connector.
///
/// # Errors
/// One line naming the key that breaks its rule.
pub(super) fn check_connector(manifest: &Manifest) -> Result<(), String> {
    let Some(connector) = &manifest.connector else {
        return Ok(());
    };
    if connector.secrets.is_empty() {
        return Err("[connector] secrets lists no secret".to_owned());
    }
    for secret in &connector.secrets {
        if !fits(secret, 64, |b| {
            b.is_ascii_alphanumeric() || b"_.-".contains(&b)
        }) {
            return Err(format!(
                "[connector] secrets entry {secret:?} does not match ^[A-Za-z0-9_.-]{{1,64}}$"
            ));
        }
        if let Some(name) = built_in(secret) {
            return Err(format!(
                "[connector] secrets entry {secret} is the secret of the built-in connector {name}"
            ));
        }
    }
    if connector.hosts.is_empty() {
        return Err("[connector] hosts lists no host:port".to_owned());
    }
    let plain = |entry: &str| split_port(entry).is_some_and(|(host, _)| labels(host).is_some());
    if let Some(host) = connector.hosts.iter().find(|h| !plain(h.as_str())) {
        return Err(format!("[connector] hosts entry {host:?} is not host:port"));
    }
    if let Some(method) = &connector.check_method
        && !fits(method, 16, |b| b.is_ascii_uppercase())
    {
        return Err(format!(
            "[connector] check_method {method:?} does not match ^[A-Z]{{1,16}}$"
        ));
    }
    if let Some(header) = &connector.check_header
        && !fits(header, 64, |b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(format!(
            "[connector] check_header {header:?} does not match ^[A-Za-z0-9-]{{1,64}}$"
        ));
    }
    if let Some(path) = &connector.check_path
        && !path.starts_with('/')
    {
        return Err(format!(
            "[connector] check_path {path:?} does not start with /"
        ));
    }
    if connector.check_accept.as_deref() == Some("") {
        return Err("[connector] check_accept is empty".to_owned());
    }
    let Some(links) = &connector.guide_links else {
        return Ok(());
    };
    let link = |l: &str| l.is_empty() || l.strip_prefix("https://").is_some_and(|r| !r.is_empty());
    if let Some(bad) = links.iter().find(|l| !link(l.as_str())) {
        return Err(format!(
            "[connector] guide_links entry {bad:?} is neither https://... nor \"\""
        ));
    }
    let steps = connector.guide.as_ref().map_or(0, |g| g.en.len());
    if links.len() != steps {
        return Err(format!(
            "[connector] guide_links has {} entries for the {steps} steps of guide_en",
            links.len()
        ));
    }
    Ok(())
}

/// The registry entry whose grant the operations `names` of a manifest's `rights.operations`
/// are of (ADR-0194 section 5); none when it names none.
///
/// # Errors
/// A name no OAuth entry of the registry declares, or names of two entries.
pub(super) fn grant_of(names: &[String]) -> Result<Option<&'static Connector>, String> {
    let mut entry: Option<&'static Connector> = None;
    for name in names {
        let Some(owner) = CONNECTORS.iter().find(|c| match &c.check {
            Check::OAuth(oauth) => oauth
                .services
                .iter()
                .any(|s| s.operations.iter().any(|op| op.name == name.as_str())),
            Check::Header(_) => false,
        }) else {
            return Err(format!(
                "operation {name} is declared by no built-in grant of the registry"
            ));
        };
        match entry {
            Some(first) if first.name != owner.name => {
                return Err(format!(
                    "operation {name} is of {}, another grant than {}'s; one plugin calls with one",
                    owner.name, first.name
                ));
            }
            _ => entry = Some(owner),
        }
    }
    Ok(entry)
}

/// The name of the built-in connector whose credential `secret` is.
fn built_in(secret: &str) -> Option<&'static str> {
    CONNECTORS
        .iter()
        .find(|c| c.secrets.contains(&secret))
        .map(|c| c.name)
}

/// Whether `text` is 1 to `max` bytes, each `allowed`.
fn fits(text: &str, max: usize, allowed: fn(u8) -> bool) -> bool {
    (1..=max).contains(&text.len()) && text.bytes().all(allowed)
}

/// The host and port of `entry` when its port is 1 to 65535 in at most five digits.
fn split_port(entry: &str) -> Option<(&str, &str)> {
    let (host, port) = entry.rsplit_once(':')?;
    let ok = fits(port, 5, |b| b.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|p| p != 0);
    ok.then_some((host, port))
}

fn network_entry(entry: &str, own: bool) -> Result<(), String> {
    let refused = || format!("rights.network entry {entry:?} is not {NETWORK}");
    let (host, port) = split_port(entry).ok_or_else(refused)?;
    if host == "*" && port == "443" {
        return if own {
            Ok(())
        } else {
            Err(format!(
                "rights.network entry {entry:?} is allowed only for an own plugin"
            ))
        };
    }
    let ok = match host.strip_prefix("*.") {
        Some(domain) => labels(domain).is_some_and(|n| n >= 2),
        None => labels(host).is_some(),
    };
    if ok { Ok(()) } else { Err(refused()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|n| (*n).to_owned()).collect()
    }

    #[test]
    fn operations_name_one_grant_of_the_registry() {
        assert_eq!(grant_of(&[]).map(|e| e.map(|c| c.name)), Ok(None));
        let mail = names(&["gmail.messages.list", "calendar.events.insert"]);
        assert_eq!(
            grant_of(&mail).map(|e| e.map(|c| c.name)),
            Ok(Some("google"))
        );
        assert_eq!(
            grant_of(&names(&["gmail.messages.send", "gmail.messages.sendAll"]))
                .map(|e| e.map(|c| c.name)),
            Err(
                "operation gmail.messages.sendAll is declared by no built-in grant of the registry"
                    .to_owned()
            )
        );
    }
}
