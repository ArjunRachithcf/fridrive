# FriDrive

FriDrive makes all of one person's devices act as one Library: it keeps enough encrypted Copies in the right Stores, removes proven duplicates, keeps history and files paperwork on its own. Rust Agent (one per Device), `fri` command line, Flutter app later. v1: Mac and Linux. Licence: MIT OR Apache-2.0.

## Read before working

- `docs/spec.md`: the product spec (the online copy with the architecture diagram is canonical: https://claude.ai/artifact/B8EKE3zdjpSPHxra1Mmwj2).
- `GLOSSARY.md`: use these terms exactly, in code, tests, issues and commits.
- `docs/adr/`: decisions already made. Surface a conflict instead of silently overriding one.
- `docs/design/catalog.md`: the Catalog's chosen interface.

## How we build

- Build the smallest complete thing the ticket needs; nothing speculative. (Ponytail, default level.)
- Each ticket is a vertical slice that runs end to end; tests go through module interfaces, never internals.
- Add a swap point only where two real implementations exist, plus a fake for tests.
- The Agent owns all state; every client talks to it over the local socket (ADR 0002).
- CI runs on the Mac only at night: put the label `mac` on a pull request that touches the watcher in `folders.rs`, the launchd code in `service.rs`, `disk.rs` or `app/macos`.

## Agent skills

### Issue tracker

GitHub Issues on the author's own `fridrive` repository, via `gh`. See `docs/agents/issue-tracker.md`.

### Domain docs

Single-context: `GLOSSARY.md` and `docs/adr/` at the root. See `docs/agents/domain.md`.
