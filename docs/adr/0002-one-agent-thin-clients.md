# One Agent per Device, every interface is a thin client

The Agent owns all state on a Device (the SQLite index, keys, chunk cache, transfers). The Flutter app, the `fri` command line, the macOS File Provider extension and the Linux FUSE mount talk to it over one local socket and never open the database or keys themselves. We chose this over linking the Rust engine into the app with flutter_rust_bridge, which would have put two writers on the same database and duplicated key handling in every process.
