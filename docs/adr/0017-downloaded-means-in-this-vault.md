# Downloaded means in this Device's Vault; Remove download only while the Rule holds; Pins are Catalog records

Status: Accepted, 2026-12-10. Arjun chose to refuse Remove download when it would break the Rule (option 1).

## Downloaded

A File is downloaded on a Device when its newest Version is in that Device's Vault, the meaning `files` and `get` already use (a Placeholder is a File whose newest Version is not). Opening a Placeholder in the Drive fetches it the way `get` does: from a local-disk Store, else another Device, else Proton, into the Vault, recording the Copy there. The Drive's plain contents are made from the Vault: a file in the FUSE Drive's cache folder, or the file File Provider keeps after `fetchContents`. So `fri files`, the Planner and both Drives agree on what is here.

## Remove download

"Remove download" frees one Device (spec decision 21):

- The Drive drops its plain contents (File Provider evicts the item; FUSE deletes its cached file).
- The Agent removes the Version from this Device's Vault and records the Copy gone, **only if the Rule is still met by Copies elsewhere**. Otherwise it is refused, saying which Rule and how many Copies there are; the Planner never undoes a removal by putting the Copy straight back, as the removal is only allowed when it is surplus.
- A File whose home is this Device (its original is in a watched folder here) cannot be freed here: the original is on disk anyway.

Removing from the Vault is new: packs hold many Versions (ADR 0005), so the Vault needs to forget a Version's chunks and rewrite a pack once enough of it is unused. That is its own ticket.

## Pins

A Pin is a Catalog record, `Pinned { file, device }` / `Unpinned`, so every Device and the Planner see it: a pinned File is fetched and kept in that Device's Vault, and Remove download on it unpins it first. File Provider reflects a Pin as the item's content policy `downloadEagerlyAndKeepDownloaded`; FUSE has no such flag, so `fri pin` and `fri free` set it from the command line. Recently opened Files staying local (smart pins) comes after, as a Planner rule over Pins with an expiry.

## Considered Options

1. **Refuse Remove download that would break the Rule** (chosen): never below the minimum, says why.
2. **Always allow it, the Planner fetches the Copy back somewhere else first**: the user's click always frees space, but the File is below its minimum for a while (an Alert, spec) and the click may download it to another Device.
3. **Keep the Vault Copy, drop only the Drive's plain contents**: needs no Vault change, but frees about half of what the user expects, so not what "frees one Device" says.

## Sources

- Apple forum, keeping an item downloaded with `.downloadEagerlyAndKeepDownloaded`, and it blocking eviction: <https://developer.apple.com/forums/thread/762894>, <https://developer.apple.com/forums/thread/741529>
- Eclectic Light, Pinning in iCloud Drive through `NSFileProviderContentPolicy`: <https://eclecticlight.co/2024/09/16/sequoia-introduces-pinning-to-icloud-drive/>
