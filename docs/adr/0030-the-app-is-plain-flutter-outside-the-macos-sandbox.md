# The app is plain Flutter, and runs outside the macOS sandbox

Status: Accepted, 2026-12-23 (#260), with the first slice of the control centre (#259).

## Decision

1. **The macOS app is not sandboxed.** The Agent's socket is in the user's home (`~/Library/Application Support/FriDrive`, or `FRIDRIVE_HOME`), which a sandboxed app cannot open: the sandbox gives it a home of its own. An app group container would be a place both reach, but needs a paid developer team's signature, which an app built here has not, and would move the Agent's home for every client. The socket is the user's own (mode 0600), so the app can do what `fri` can, no more. The price: no Mac App Store, which FriDrive does not aim for. Signing and notarising do not need the sandbox.

2. **State is held with what Flutter has, no package.** `AgentLink`, a `ValueNotifier`, keeps the one connection and what the Agent last said; widgets listen to it. The Agent owns all state (ADR 0002), so the app has little: which section is shown, and what `status` said.

3. **`app/lib` has four folders.** `agent/` is the Dart client (ADR 0007) and knows nothing of the interface; `look/` is the design as values and shapes, and knows nothing of the Agent; `desktop/` is what the app does with files outside the Agent (point 5); `window/` is the screens, and uses all three.

4. **The glass is drawn once, not blurred at every frame.** *(Replaced by ADR 0031: there is no glass any more. The last two sentences still hold.)* The backdrop never moves, so it and how it looks through glass are drawn small, once a theme. Where the system asks for high contrast or less transparency, surfaces are opaque. Flutter's engine does not tell an app the Mac's settings for motion, transparency and contrast, so the Runner does.

5. **The app opens Files, and never runs one** (#267). It starts the system's own opener (`xdg-open`, `/usr/bin/open`) by name with the file as a percent-encoded URI, never through a shell, and only for a plain file that the Agent says is that File on this Device (`FileVersions::on_disk`). What opening could run is refused, by its first bytes (`#!`, ELF, Mach-O, `MZ`), its ending (`.desktop`, `.command`, `.exe`, a link file and the like) or, having no ending, its mark as executable: a synced File may come from any Device, and a click in a search is no decision to run a program. The file manager, which the app opens at that File instead, asks as the system does.

6. **A package with native code is taken only for what Flutter has no part for** (#271). The first is `file_selector`, of the Flutter team (BSD-3-Clause), for the system's own dialog to pick a folder in: on Linux it brings a small C++ plugin that opens GTK's file chooser, on the Mac a small Swift one that opens `NSOpenPanel`, which needs no entitlement outside the sandbox (point 1). It gives back a path and does nothing with it; a path can be typed as well, so nothing depends on it. Its parts for other systems, and the packages those need, are in the lock file but not in these two builds.

## Consequences

- An event that carries what changed is applied to the `status` the app holds. What no event carries (a File short of the Rule, the counts) is read with `status` again when the Catalog changed, at most every 5 seconds, at once after what the person did here and the Agent confirmed, and once a minute without any event, which also notices an Agent that no longer answers.
- On Linux the Runner has GTK draw the title bar as dark as the window, as GTK 3 follows only its own settings; a title bar that the window manager draws stays as that has it.
- A test compares the names in the Dart client with the Rust source, so a reason or event added there fails the app's tests until the app knows it.
- The bundle id is `org.fridrive.app`, beside the Agent's `org.fridrive.agent`. The program is `fridrive-app` on Linux, as `fridrive` is the command line's long name (spec).
