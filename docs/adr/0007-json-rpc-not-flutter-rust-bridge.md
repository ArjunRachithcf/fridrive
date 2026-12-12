# Apps speak JSON-RPC to the Agent; no flutter_rust_bridge

The spec planned flutter_rust_bridge to put the Rust core under the Flutter app. Once every client talks to the Agent over a local socket (ADR 0002), there is nothing to bridge, so the protocol is JSON-RPC over that socket with push notifications, and the Flutter app uses a small hand-written Dart client covered by one test that runs it against a real Agent. This drops a code generator and a per-platform build step; the price is keeping about 15 calls in step by hand, which the monorepo and that test make cheap.

Amended by ADR 0026 (#164): push notifications are opt-in per connection, after `subscribe`, so clients that never subscribe get only replies.
