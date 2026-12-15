# Pinned chunks go on the Catalog's word once it is shown whole

Status: Accepted, 2026-12-15 (#171). It amends ADR 0025, decision 5 (Pinned), and builds on ADR 0010's rollback detection. No prompt asks the person anything: every case below that cannot be shown keeps its chunks pinned.

## Context

Since #167 the Vault pins every chunk it held when it first counted its writes, and every chunk another Agent stored since without counting (ADR 0025, 5). A pinned chunk never goes, so every Vault in use before #167 keeps all it held then, and every Version let go since that shares those chunks gives nothing back. The Catalog knows which Versions need them, but its word alone is not safe: a Catalog restored from a backup lacks the very Versions at risk, those recorded after the backup, and it may have been restored before the upgrade.

## Decision

1. **What must be shown.** A pinned chunk is needed only by a Version some Catalog names: its record holds its chunk list, so a Version no Catalog and no Catalog Copy names can be read by no Device and rebuilt by no recovery, and its chunks are nobody's. A Version this Vault holds without a counted put was written or held here by this Device, which recorded it, or its Copy here, in a change of its own. A restore brings back a whole earlier Catalog, so a Catalog holding that change holds every change it held when the change was made, the Version's record among them. So the Catalog's word is safe once it lacks no change of this Device's that any other Catalog holds: the Catalog is then **shown whole**.
2. **How it is shown** (`forget::show_whole`), all since the Agent started, so after the Vault pinned anything:
   - **Every other Device in the Library** showed it in a sync this Device asked of it (`Links::shown_whole_by`). The Device asked answers last, after the count of changes new to it, with the newest of the asker's own changes it holds, by number and signature (`Catalog::heads`). The asker checks that its Catalog holds that very change (`Catalog::holds_heads`): each change names the signature of the one before, so it then holds every change of its own the other holds, the very same. Comparing counts alone is not enough: a Catalog restored and making as many changes again has another's count with other changes. It also checks that its Catalog holds every change the other's Frontier named when the round started, so a Device approved by a change it lacked becomes known, and must show it too.
   - **No Device was ever removed.** A removed Device may hold such a change, and may still hand it over when it syncs (ADR 0010), but is never asked.
   - **Every generation of every Catalog Copy** in each Store this Device reaches, retired ones aside, is read (`every_catalog_copy`) and taken in. A Catalog Copy is how a change of a Device with no other Device reaches anywhere, and the generation kept before the newest may hold changes the newest, put by a restored Catalog, lacks. A change of its own there that the Catalog lacks stops the Device (ADR 0010), and nothing is shown. Another Device's Catalog Copies hold only what its Catalog held, which it showed.
   - **Not stopped, and holding what it held when last shown whole**, if it ever was.

   The Vault then keeps the newest change of every Device the Catalog holds, by number and signature (`Vault::shown_whole`). The Mover tries while Versions let go wait on it, at most once each `RETRY` while it cannot.
3. **While it counts.** Pinned chunks go on the Catalog's word only while the Catalog holds every change the Vault kept (`forget::whole`), checked at every forget, and again with the Vault held. A Catalog restored from a backup made before then does not, so nothing pinned goes, and it is never shown whole again: what it lacks may name Versions at risk. Versions held here after then put their chunks and are counted (ADR 0025, 5), so a later restore cannot lose them either. An older Agent's writes are not counted: when the Vault opens and finds a chunk with no put that no write discarded here left, or a list from #163, the word no longer counts until the Catalog is shown whole again (`Vault::whole_at`). A write discarded here notes its chunks left with no put (`discarded`) for that.
4. **How chunks go: the forget of ADR 0025, nothing else.** A Version let go, forgotten while the Catalog is not shown whole, some of whose chunks only a pin kept, is noted in the Vault (`Vault::pin_held`) and leaves the list. Once the Catalog is shown whole, the Mover lists those let go again (`Vault::relisted`), and they are forgotten as any Version let go is: a pinned chunk goes only when no Version the Catalog names keeps it, no Job, write or read holds it, and every counted put of it is answered by a Version let go. A counted Version now answers for its put of a pinned chunk too, as that put is its own.

## Cases

- **A Library of one Device**: no Device to show it; its Catalog Copies alone. One with no Store besides its Vault sent its changes nowhere, so it is shown whole at once.
- **A Device offline for a long time**: the Catalog is not shown whole until it syncs, as it may hold a change of this Device's from before the restore. A Device reached only through a mailbox (ADR 0014) never shows it, so its chunks stay pinned.
- **A removed Device**: never shown whole. Every rejoin and every recovery removes a Device (ADR 0009, 0010), so such a Library keeps its pinned chunks for good. A Device that rejoins keeps its Vault, whose Versions its old self recorded: that old self is the removed Device, and its changes are the ones at risk.
- **A Device on an older build**: it sends no heads, so the Catalog is not shown whole until it is updated. An older Device asking reads no further than the count, so the heads cost it nothing.
- **A Store this Device reaches that cannot be read now**, as a disk unplugged: tried again after `RETRY`.

## Effects

- Every Vault whose Library shows its Catalog whole frees the pinned chunks of Versions it lets go from then on, and of those it let go since this change.
- Versions let go and forgotten under #167, before this change, were not noted, and keep their pinned chunks.
- Showing the Catalog whole reads every Catalog Copy in each Store this Device reaches once: up to about four times the Catalog from each (ADR 0012), downloaded from Proton. The Mover waits meanwhile. It is done again only after an older Agent ran on the Vault.
- A Catalog Copy read in may show a Device it was rolled back, as one read when the Agent starts does.
- The Vault keeps about 100 bytes for each Device, and 16 for each Version let go some of whose chunks only a pin kept.
- A backup of `library.sqlite` that FriDrive never saw sent anywhere is not a Catalog it can ask: restoring one newer than the Catalog after pinned chunks went can name Versions whose chunks went. Only a backup restored over a newer Catalog, then that one restored again, does this; ADR 0010 already has such a Device join again.

## Considered Options

- **Read every other Catalog and Catalog Copy, with no removed Device** (chosen): needs nothing from the person, and keeps chunks pinned wherever the proof cannot be made.
- **The person confirms the Catalog was never restored**: frees the most, but asks something the person may not know, and a wrong answer loses data.
- **Free on the Catalog's word at the upgrade**: a Catalog already restored lacks the Versions at risk.
- **Compare Frontiers**: a Catalog restored that made as many changes again counts the same as another holding the changes it lost.
- **Turn pins into puts of every Version the Catalog names, once shown whole**: no word to check at every forget, but a Version let go before never answers its new put, and a Version not held here never is let go, so most pinned chunks would stay for good.
- **Keep only this Device's newest change as the mark**: enough by decision 1, but keeping every Device's costs as little and needs no argument about whose changes matter.
- **Let a removed Device pass**: most Libraries that rejoined or recovered a Device could free their pins, but a removed Device may hold a change of this Device's and hand it over later.
- **Read only the newest Catalog Copy, as recovery does**: the generation kept before it may hold changes a restored Catalog's first put left out.
- **Free the pinned chunks no Version names, wherever they came from**: also frees what crashes and stale reads left, but ADR 0025 forgets only what this Device let go of.
