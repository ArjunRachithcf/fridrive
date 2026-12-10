# The Mac Drive is a host app with a File Provider extension, built unsigned for Arjun's Mac first; the Agent moves into the app bundle

Status: Accepted, 2026-12-10. Arjun chose to start with an unsigned build for his own Mac; he will sort out Apple Developer Program signing and notarisation when it is time, and that work comes last (ticket 10l). The socket location is the recommendation, option 1, checked on the local build in 10i.

## What macOS requires

- A File Provider extension adopting `NSFileProviderReplicatedExtension` and `NSFileProviderEnumerating` (macOS 11+), with the system keeping dataless and materialised items itself. It ships inside a host app bundle, which adds the domain with `NSFileProviderManager.add(_:)`.
- App extensions on macOS must use the App Sandbox. So the extension cannot open `~/Library/Application Support/FriDrive/agent.sock`, where the Agent's socket is today.
- Since macOS 15, app group containers are protected even from unsandboxed apps: a process outside the group touching one triggers "would like to access data from other apps". A group named `<Team ID>.<name>` needs no provisioning profile on macOS; the system checks the prefix against the signing team.
- Distributing outside the App Store needs a Developer ID certificate and notarisation, which come with the paid Apple Developer Program (99 USD a year). Whether a free personal team can even run the extension locally is unclear in Apple's material; plan on the paid membership.

## Decision

- **First, unsigned, for Arjun's Mac only.** "Unsigned" means no Developer ID and no notarisation: Xcode builds and signs for this Mac only (Sign to Run Locally, or the free Personal Team that comes with an Apple ID), and the app runs from Arjun's Mac without Gatekeeper's check because it was built there, not downloaded. The app group is named after whatever team signs it. If the extension or the app group will not load with local signing alone, 10i stops and asks Arjun rather than working around the sandbox.
- **One Xcode project in the repository** (`mac/FriDrive.xcodeproj`, per ADR 0004): a small host app `FriDrive.app` (no UI beyond a menu-bar item until the Flutter app arrives) and the extension `FriDriveDrive.appex`, both Swift, both members of the app group `<TeamID>.app.fridrive` (the local team's ID until 10l).
- **The extension is a thin client** (ADR 0015) with a hand-written Swift JSON-RPC client, like the Dart one (ADR 0007), covered by a test run against a real Agent.
- **The Agent's socket and the Drive's fetch folder move into the group container** on the Mac (`~/Library/Group Containers/<TeamID>.app.fridrive/`, about 75 characters for `agent.sock`, under the 104-byte limit). `fri` and the Agent find it through `fridrive_protocol::home`.
- **The Agent ships inside the app bundle**, signed with the same team and the group entitlement, registered as a launch agent with `SMAppService.agent(plistName:)` (macOS 13+) instead of the plist `fri service install` writes today (09a). Otherwise macOS 15 asks the user whether the Agent may touch the group container. On Linux nothing changes.
- **CI** builds the Xcode project unsigned on the macOS runner and runs the Swift client test against an Agent.
- **Later, when Arjun is ready:** signing with Developer ID and notarising run on his Mac (`xcodebuild archive`, `notarytool submit --wait`, `stapler staple`), with credentials kept in his keychain, never in the repository or CI. Until then the Mac Drive runs only on the Mac that built it.

## What needs Arjun

Now:

1. Approve the FriDrive login item and enable the File Provider in System Settings once, on first run of the local build.

When it is time to sign (10l):

1. **Enrol in the Apple Developer Program** (individual, 99 USD/year) and give the Team ID; without it there is no Developer ID signing or notarisation.
2. **Create a Developer ID Application certificate** and an app-specific password or API key for `notarytool`, stored in his keychain.

## Considered Options

Signing:

1. **Unsigned first, for Arjun's Mac** (chosen): nothing waits on Apple; the Drive can be used and tested on the one Mac that matters now. Not installable on another Mac until 10l.
2. **Developer ID and notarisation from the start** (the proposal): installable anywhere, but every Mac ticket waits on the membership.

Socket location:

1. **The app group container, the Agent signed into the group** (recommended, used): works with the sandbox as designed, no exceptions, no prompts.
2. **Keep the socket where it is and give the extension a sandbox exception** (`com.apple.security.temporary-exception.files.home-relative-path.read-write`): allowed for Developer ID, keeps the Agent a bare binary, but temporary exceptions are discouraged and the Agent's whole folder becomes reachable from the extension.
3. **An XPC Mach service the Agent registers**: the native way, but a second transport beside the socket, against ADR 0002.

## Sources

- Apple, Replicated File Provider extension: <https://developer.apple.com/documentation/fileprovider/replicated-file-provider-extension>
- Apple, Accessing app group containers in your existing macOS app (macOS 15 protection, `<Team ID>.` groups): <https://developer.apple.com/documentation/xcode/accessing-app-group-containers>
- Apple forums, Team ID prefix avoids the macOS 15 prompt: <https://developer.apple.com/forums/thread/758358>
- Apple forums, macOS app extensions must be sandboxed: <https://developer.apple.com/forums/thread/798886>
- Apple, Notarizing macOS software before distribution: <https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution>
- Apple, `SMAppService`: <https://developer.apple.com/documentation/servicemanagement/smappservice>

## Consequences

`fri service install` on the Mac changes from writing a plist to asking the app to register its launch agent; the Agent's home folder moves, so an existing Mac Library is moved once on first start of the bundled Agent (keys, Catalog, Vault), with the old folder kept until the move is checked. The Linux FUSE Drive needs none of this and can ship first. Moving from the local team to Developer ID in 10l renames the app group, so the socket and fetch folder move once more then, as above.
