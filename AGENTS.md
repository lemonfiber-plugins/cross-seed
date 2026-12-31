# AGENTS.md — lemonfiber-plugins/cross-seed

> **Start at the roadmap and board on [lemonfiber.app](https://lemonfiber.app),
> rendered from the report of where every unreleased version stands. Then the
> rules** every repository shares:
> [working in the repositories](https://github.com/lemonfiber/spec/blob/main/50-governance/working-in-the-repositories.md)
> and [the rules for agents](https://github.com/lemonfiber/spec/blob/main/50-governance/ai-contributors.md).
> This file holds only what is true of this repository.

## What this repo is

cross-seed as a first-party lemonfiber plugin: `plugin.toml` and the adapter that
speaks the `torrent.crossseed@1` contract in front of cross-seed. A pass that adds is
asked of cross-seed's API; a dry run is asked of the rehearsal instance beside it.
What a pass decided is read from cross-seed's own record, `cross-seed.db`, read-only,
and from the results cross-seed posts the adapter. A pass that only just started is
awaited for up to five seconds before it is answered as running. The adapter is the
Rust crate at the root, built on `lemonfiber-adapter-kit` from the core at the commit
`Cargo.toml` pins, into the image the `Dockerfile` builds. `release.yml` publishes that image from every
commit on `main` and from the train's tag. The
[bundle contract](https://github.com/lemonfiber/spec/blob/main/20-architecture/contracts/bundle.md)
says how the catalogue pins this repository and how lemonfiber carries it.

## The rules you cannot break

- **The plugin id is the service's id** (`ARCH-R266`).
- **cross-seed's record is read, never written.** `cross-seed.db` is in write-ahead log
  mode; it is opened through a `mode=ro` URI, never `immutable`, which would skip the
  log. A record that cannot be opened read-only is a cross-seed that is not running, and
  the adapter answers it unavailable. `fixtures/record/` is the record the pinned
  cross-seed wrote; the tests read it, and write into a copy as cross-seed would.
- **A dry run adds nothing to the torrent client.** It is asked of the rehearsal
  instance, which reaches the client `readonly:` and saves what it finds instead of
  adding it, linking nothing.
- **What is handed is written beside the configuration, never into it.** `use_client`
  and `use_indexers` keep what was last handed owner-only in the adapter's configuration
  directory and write `lemonfiber.json` into each instance's from it whole, owner-only;
  `config.js` spreads that file last, so what the operator sets there by hand stands
  until lemonfiber hands the same key. cross-seed reads its configuration only as it
  starts, and leaves the digest of what it read in `lemonfiber.read`. So a file written
  anew answers `on-restart`, as does one cross-seed does not run with yet, one it runs
  with `unchanged`, and a dry run writes nothing.
- **How cross-seed matches and links is the adapter's.** `lemonfiber.json` sets it for
  both instances over whatever `config.js` says: `partial` matching, hardlinks only, every
  piece checked before a match seeds, and nothing resumed short of complete, so a match
  that lacks a piece stays paused and nothing is downloaded. A match of the item's sizes under
  other names or folders and a match the torrent adds small files to are near-misses, a match of some of
  the files a partial, and neither is counted among the matches. Exclusions stay the
  operator's, set by hand as `config.js`'s `blockList`.
- **Every result cross-seed posts proves itself with the token in its path**, the
  `token` the core writes to the adapter's `upstream.json`, read again for each post and
  compared in constant time before the body is read; while there is none, every post is
  refused. The
  body is read up to `LARGEST`; one that does not parse, names more than `HASHES_MOST`
  info hashes or trackers, an info hash that is not 40 or 64 hex digits, or a name,
  tracker or result longer than `NAME_LONGEST` or a path longer than `PATH_LONGEST` is
  refused whole, never cut short; and at most `MOST`
  outcomes are held for each instance, kept owner-only in the adapter's configuration
  directory.
- **Its starting files are under `config/cross-seed/`** (`ARCH-R271`), and carry
  cross-seed's key as the minted secret `upstream-key`.
- **Every service declares `reaches` and `asks_for`** (`ARCH-R270`).
- **No Python here.** The reader is spec's `first-party-plugin` workflow's.
- **No `unwrap`, `expect`, `panic` or indexing** outside tests. The lints in
  `Cargo.toml` are the core's.
- **The core's crates move with the train.** The `rev` in `Cargo.toml` is the core
  commit `targets.toml` names, the same for every `lemonfiber-*` crate.
- **Moving cross-seed's digest** means taking `fixtures/record/` again from the new
  image where its record changed, and recording every response again against it in the
  same change; `build.rs` reads `RELEASE` and `DIGEST` from `plugin.toml`, their one
  home.
