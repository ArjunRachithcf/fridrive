# The protocol serves a GUI as well as `fri`

Status: Accepted, 2026-12-12 (#164). Arjun asked that the Flutter control centre never lose ability or ease of use because the protocol was shaped around `fri`. The principle is his; the push events and structured Alerts below are its first slice, and the rest of #164 follows it ticket by ticket. It settles ADR 0007's push notifications, which were promised but never built.

## Context

The Flutter app will talk to the Agent over the same socket as `fri` (ADR 0002, ADR 0007). An audit (#164) found the protocol shaped around a one-shot terminal client: no way to hear what changes, so `fri join` polled `status` every 100 ms, and a GUI would have to poll a call that works out every File short of the Rule; Alerts that were prose only, built by `format!`, so a GUI could not tell one kind from another, link it to its Store, or word it in another language; and Agent replies that told the user to run `fri` commands, which a GUI user is not using.

ADR 0007 says the protocol is "JSON-RPC over that socket with push notifications", but none existed, and `Client::call` read the next line as its own reply, so a notification would have broken every client already written.

## Decision

**Every capability is reachable over the socket as structured data: typed fields, stable ids for every entity, a stable error code with data for every failure, and events for every change. `fri` only parses arguments and formats; it decides nothing a GUI would also need. No Agent reply names a `fri` command.**

How the first slice follows it, and how ADR 0007's push notifications are settled:

1. **Events are opt-in, per connection.** A client calls `subscribe`; from then on the Agent also writes JSON-RPC 2.0 notifications on that connection: `{"jsonrpc":"2.0","method":"event","params":<Event>}`, with no `id`. A connection that never subscribes gets only replies, line for line as before, so every client written before keeps working unchanged and the protocol version stays the same. A client that subscribed tells a reply from an event by its `id`; the Rust `Client` keeps events that arrive while a call waits and hands them out with `next_event`.
2. **Events say what changed from the moment of subscribing.** A client subscribes, then reads the state once (`status`), then follows the events. Each event carries the whole thing that changed (the Alert, the Store, the sync), so the client needs no call to show it: `catalog_changed`, `alert_raised` (also when an Alert's data changes; one with an `id` already shown replaces it), `alert_cleared`, `store_changed` (including Copies waiting to be put, as progress), `sync_changed`, `review_changed`, `join_asked` and `join_ask_ended`. A `join_asked` leaves out the code, so the user still compares it on the Device joining. A client too slow to read loses events rather than holding the Agent up, and is sent `missed`, after which it reads the state again. An event or Alert kind a client does not know arrives as `unknown` or `other`, so an older client survives a newer Agent.
3. **The Agent works events out the way `status` does.** One task wakes when the Catalog, the health of Stores and Devices, or the requests to join change, and every 10 seconds for what changes with time alone, such as a Store failing for over a day becoming an Alert. It sends what differs from what it last sent, and does nothing while no client listens. `status` and the events share one function each for the Alerts, Stores and syncs, so they never disagree.
4. **Alerts are data first.** Each has a stable `id` (the same while the same thing is wrong, such as `store_failing:<store id>`), a `kind` (`store_failing`, `store_retiring`, `store_unreached`, `rule_unmeetable`), the `store` it is about by id (Stores in `status` now carry their `id`), and `data` with the numbers it is about (when a Store is retired, how many Versions only it holds, the Rule and what the Stores lack). `what` and `why` stay, in English, for a client that does not know the kind; they name no command. `fri` words the next step from the kind.
5. **One request at a time per connection stays.** Events are written by their own task, so they flow while a long call runs; long calls returning at once with an operation id and a cancel are a later ticket of #164.

## Consequences

- `fri join` waits for a `sync_changed` event instead of polling `status`, and a GUI never needs to poll.
- An Alert about a File or a Device gets a field naming it when the first such Alert is built (a Device asking to join, a File below its minimum Copies); none exists yet, so none was added.
- `status` problems, the reason a Device stopped, `Failing::why`, errors without data, and the other replies that still name `fri` commands remain prose for now; #164 lists them, and each is brought under this principle in its own ticket.
- A new `fri` talking to an Agent from before this ADR at the same protocol version cannot subscribe; `fri join` then says `fri rules` shows the Rule once caught up, as when catching up took too long.
