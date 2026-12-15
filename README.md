# cross-seed for lemonfiber

**Seeds the same release on other trackers from the files already on disk.**
The bundle offers cross-seed and does not ship it. Without it: each release seeds only
on the tracker it came from.

## How lemonfiber carries it

This repository holds cross-seed's manifest and the adapter that speaks lemonfiber's
`torrent.crossseed` contract in front of it: a Rust crate built on the core's adapter
kit, into the image `ghcr.io/lemonfiber-plugins/cross-seed`, published from every
commit on `main` and from each tag the release train cuts. A pass that adds is asked of
cross-seed's API with the key lemonfiber minted; a dry run is asked of a rehearsal
instance beside it, which saves what it finds instead of adding it. What a pass decided
is read from cross-seed's own record, read-only, and from the results cross-seed posts
the adapter. The torrent client and the indexers lemonfiber hands the adapter are
written to `lemonfiber.json` beside each instance's configuration, which that
configuration reads last, and are in force once each restarts.

## What is here

| Path | What it is |
| --- | --- |
| `plugin.toml` | The plugin's manifest |
| `Cargo.toml`, `src/` | The adapter, built on `lemonfiber-adapter-kit` |
| `Dockerfile` | The adapter's image |
| `config/cross-seed/` | The configuration cross-seed starts with, written into its configuration directory |
| `fixtures/record/` | The record the pinned cross-seed wrote, which the adapter's tests read |
| `targets.toml` | The lemonfiber its checks run against, and the core the adapter is built on |
| `proofs.json` | What those checks said, committed |
| `status.toml` | The requirements this repository holds |

## Checks

The plugin verdict is one job of spec's
[`first-party-plugin`](https://github.com/lemonfiber/spec/blob/main/.github/workflows/first-party-plugin.yml)
workflow: the manifest as the lemonfiber `targets.toml` names reads it, every proof
against its recording, and every pinned digest. `rust.yml` holds the adapter to its
format, lints, tests, every line covered and its dependency policy. This repository
holds no Python of its own. `just ci` runs the gates that need nothing but this tree.

## Licence

The adapter and the data in this repository are under the licence in `LICENSE`.
cross-seed itself is under the Apache License 2.0 and is not distributed here: this
repository names an image, it does not contain one.
