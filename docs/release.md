# Cutting a release

1. Raise the version in both places: `version` under `[workspace.package]` in `Cargo.toml` (then run `cargo build`, which writes it into `Cargo.lock`) and `version` in `app/pubspec.yaml`, with the number after its `+` one higher.
2. If any call, field, reason, kind or event was added to the socket protocol since the last release, raise `PROTOCOL_VERSION` and `OLDEST_PROTOCOL` in `crates/protocol/src/lib.rs`, and `protocolVersion` and `oldestProtocol` in `app/lib/agent/wire.dart`, by one.
3. Check that the format table in `docs/design/catalog.md` names this release for any new format.
4. Update `docs/known-limits.md`.
5. Merge that to `main`, then tag it `v<version>`, such as `v0.1.0-beta.1`, and push the tag.
6. Publish the draft release that the release workflow (`.github/workflows/release.yml`) made from the tag.
7. Try the package on a clean user account on each system, Linux and Mac.
