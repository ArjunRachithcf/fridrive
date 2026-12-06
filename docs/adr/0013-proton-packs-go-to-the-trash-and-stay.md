# Packs removed from Proton Drive go to its trash and stay there

FriDrive removes a pack from a Proton Store, such as an old Catalog Copy generation or a damaged pack it puts again, by moving it to Proton Drive's trash, and never deletes anything from the trash: Proton empties it after 30 days. Until then the pack can be taken back by hand, and FriDrive can never delete the wrong item.

Trashed packs likely count against the Proton quota for those 30 days, and old Catalog Copy generations are trashed whenever the Copy is put whole (ADR 0012): at least on every start of the Agent, and also once the changes outgrow the whole Copy and after a put fails, so the trash holds up to about a month of them. That is accepted.

## Considered Options

- **Keep packs in the trash** (chosen): safe, a 30-day undo, costs quota.
- **Delete FriDrive's own packs from the trash**: frees the quota at once, but the Proton Drive CLI (cli-drive 0.9.0) cannot find a trashed item by its uid, only by path. Deleting by path after checking the uid races with a second item of the same name in the trash, and the CLI's result was not checked. Worth revisiting only if the CLI can delete by uid and say whether it did.
- **Trash fewer packs**, such as by putting the whole Catalog Copy less often on start: possible later on its own, if the quota proves short.
