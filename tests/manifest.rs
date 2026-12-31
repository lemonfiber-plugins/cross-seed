//! The manifest, as the core at the pinned commit reads it.

use toml::{Table, Value};

fn manifest() -> String {
    std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/plugin.toml")).unwrap_or_default()
}

#[test]
fn the_pinned_core_refuses_nothing_in_the_manifest() {
    let read: Result<lemonfiber_plugin::Manifest, _> = toml::from_str(&manifest());
    let refused: Vec<String> = match read {
        Ok(manifest) => lemonfiber_plugin::refusals(&manifest, &[])
            .into_iter()
            .map(|violation| format!("{}: {}", violation.location, violation.message))
            .collect(),
        Err(why) => vec![why.to_string()],
    };
    assert!(refused.is_empty(), "{refused:#?}");
}

/// The digest of the image each service the manifest's adapters front runs, or the
/// plugin's own service's where it runs no adapter yet.
fn fronted_digests(manifest: &Table) -> Vec<String> {
    let services: Vec<&Table> = manifest
        .get("service")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_table)
        .collect();
    let mut fronted: Vec<&str> = services
        .iter()
        .filter_map(|service| service.get("fronts").and_then(Value::as_str))
        .collect();
    if fronted.is_empty() {
        fronted.extend(
            manifest
                .get("plugin")
                .and_then(|plugin| plugin.get("id"))
                .and_then(Value::as_str),
        );
    }
    fronted
        .into_iter()
        .filter_map(|fronted| {
            services
                .iter()
                .find(|service| service.get("id").and_then(Value::as_str) == Some(fronted))
        })
        .filter_map(|service| service.get("digest").and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
}

#[test]
fn the_adapter_names_the_image_of_the_cross_seed_it_fronts() {
    let named: Vec<String> = cross_seed_adapter::adapter::about()
        .releases
        .into_iter()
        .map(|release| release.digest)
        .collect();
    let fronted = fronted_digests(&manifest().parse().unwrap_or_default());
    assert_eq!(
        fronted,
        vec![cross_seed_adapter::adapter::DIGEST.to_owned()]
    );
    assert_eq!(named, fronted);
}

/// The core hands a tool what its plugin asks for and nothing else. A service shares a network
/// with what it asks for alone, so the adapter asks for the torrent client and the indexers, and
/// cross-seed for the indexers: it reaches the torrent client through the adapter.
#[test]
fn it_asks_for_everything_the_adapter_is_handed() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/plugin.toml"))
        .unwrap_or_default();
    let manifest: toml::Table = text.parse().unwrap_or_default();
    let said = |ask: &toml::Value, field: &str| {
        ask.get(field)
            .and_then(toml::Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let asks: Vec<(String, String, bool)> = manifest
        .get("ask")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .map(|ask| {
            (
                said(ask, "service"),
                said(ask, "capability"),
                ask.get("each").and_then(toml::Value::as_bool) == Some(true),
            )
        })
        .collect();
    let expected = [
        ("cross-seed", "indexer.search", true),
        ("cross-seed-adapter", "download.torrent", false),
        ("cross-seed-adapter", "indexer.search", true),
    ]
    .map(|(service, capability, each)| (service.to_owned(), capability.to_owned(), each));
    assert_eq!(asks, expected);
}
