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
the adapter. The indexers lemonfiber hands the adapter are written to `lemonfiber.json`
beside each instance's configuration, which that configuration reads last, and are in
force once each restarts.

## The way to the torrent client

cross-seed reaches the torrent client through the adapter and holds no password of it. The
adapter makes a secret for each instance and passes on only the calls cross-seed makes; the
rehearsal's may change nothing.

A torrent is not added where its data already seeds on its tracker. The match is then reported
as skipped, and the file cross-seed keeps to try it again is removed.

Two torrents count as the same data where nearly all of the new one's data (at least 95 % of
its bytes) is in files that have a file of exactly the same size in the other. What that
means:

- A torrent that differs only by an extra text file is skipped.
- A single episode is skipped while the whole season seeds on the same tracker, because its
  data seeds there already. To seed both there, add the episode to the torrent client
  yourself: what you add is never refused.
- A torrent that shares only its small extras with another is added.
- Names do not count, because cross-seed matches renamed files too. So a different torrent
  whose files happen to have the same sizes is skipped as well: that costs one match.

Trackers count as one where they share a host, or where cross-seed has seen one indexer
answer torrents of both. Where the client or cross-seed's record does not answer, nothing is
added.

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
