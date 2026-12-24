# FriDrive

FriDrive makes all of one person's devices act as one Library: it keeps enough encrypted Copies in the right Stores, removes proven duplicates, keeps history and files paperwork on its own.

Early development. See [`docs/spec.md`](docs/spec.md) for the product spec and [`GLOSSARY.md`](GLOSSARY.md) for the vocabulary.

To report a security problem, see [`SECURITY.md`](SECURITY.md).

## The app

`app/` is the control centre, in Flutter 3.50, for Linux and Mac. It talks to the Agent running on the same Device and to nothing else, and asks the system to open a File or to show it in the file manager.

```sh
cargo build -p fridrive-agent   # its tests run a real Agent
cd app
flutter test
flutter run -d linux            # or macos
```

It bundles the fonts [Inter](https://github.com/rsms/inter) and [Space Grotesk](https://github.com/floriankarsten/space-grotesk) under the SIL Open Font License; the licences are in `app/fonts/`.

## Licence

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT licence](LICENSE-MIT) at your option.
