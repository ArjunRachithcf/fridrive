//! The protocol between the Agent and its clients (ADR 0002, ADR 0007).
//! Calls are added here as the tickets that need them land.

/// Version of the socket protocol; both sides refuse to talk on a mismatch.
pub const PROTOCOL_VERSION: u32 = 1;
