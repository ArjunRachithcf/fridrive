# FriDrive

FriDrive makes all of one person's devices act as one Library: it keeps enough encrypted Copies in the right Stores, removes proven duplicates, keeps history and files paperwork on its own.

FriDrive is a beta for Linux and Mac: keep the backup you have. An Agent on each Device watches the folders you add and keeps a Version of every saved change. It keeps as many encrypted Copies as the Rule asks for, on disks, in Proton Drive and on your other Devices, and syncs the Library between Devices. You can get any Version of a File back, and rebuild the whole Library from its Copies with the Recovery phrase. You work it with the `fri` command line and an app. Merging duplicates and filing paperwork are not built yet.

Start with [the guide](docs/getting-started.md). See [`docs/spec.md`](docs/spec.md) for the product spec and [`GLOSSARY.md`](GLOSSARY.md) for the vocabulary.

To report a security problem, see [`SECURITY.md`](SECURITY.md).

## The app

`app/` is the control centre, in Flutter 3.50, for Linux and Mac. It talks to the Agent running on the same Device and to nothing else, and asks the system to open a File or to show it in the file manager.

```sh
cargo build -p fridrive-agent   # its tests run a real Agent
cd app
flutter test
flutter run -d linux            # or macos
```

It bundles the fonts [Jost](https://github.com/indestructible-type/Jost) and [Red Hat Text](https://github.com/RedHatOfficial/RedHatFont) under the SIL Open Font License; the licences are in `app/fonts/`.

## Licence

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT licence](LICENSE-MIT) at your option.
