# Links between Devices use a post-quantum key exchange

Every iroh connection between Devices, the join that hands over the Library root key as much as every later sync, must use the hybrid key exchange X25519MLKEM768, so traffic recorded today stays secret if X25519 is broken later; the hybrid holds as long as either half does. The Agent's endpoint offers X25519MLKEM768 first, through rustls' aws-lc-rs provider (ring has no ML-KEM), and an endpoint hook closes any connection, in either direction, that negotiated another group, before a byte of it is read or written. A peer that offers only a classical handshake is therefore refused. It does learn this Device's direct addresses first: iroh starts NAT traversal before the hook runs. Only a Device showing the secret of an open invite (`fri invite`) may ask to join, so knowing a Device's key is not enough to make it hold a request.

A Device's iroh key is its Device key, so the Device at the other end is known from the handshake itself and is checked against the Catalog's approved Devices; no second key or mapping is kept. The two uses sign different things (TLS 1.3 signs with its own context string, Catalog ops start with `fridrive op`), so one cannot stand in for the other.

## Considered Options

- **Offer only X25519MLKEM768**: refuses classical peers during the handshake itself, but iroh shares one crypto provider with the relays' and address lookup's own TLS, and n0's public relays and DNS servers do not offer ML-KEM yet, so Devices would lose relays (spec decision 23). Those hops only carry Device connections, which stay end-to-end encrypted with the hybrid key exchange, so checking the negotiated group per connection loses nothing. Revisit once the relays offer it.
