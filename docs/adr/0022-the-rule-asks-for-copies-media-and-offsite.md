# The Rule asks for n Copies on m kinds of media, k of them offsite

Status: Accepted, 2026-12-10 (Arjun decided on #96 that the Rule is a configurable 3-2-1, and on 2026-12-10 accepted both points that were left open: kinds of media are counted by Store kind, and a Device's Vault is a Store of last resort).

## Context

The Rule is `RuleSet { min_copies, offsite: bool }`: at least n Copies, one of them offsite if asked (`fri rules --copies <n> [--offsite]`). The 3-2-1 practice asks for three things at once: n Copies, on m kinds of media, k of them offsite, so that one kind of failure (all disks of one sort, one building) cannot take every Copy. Only Copies in Stores count (ADR 0001).

## Decision

### What counts

- **Copies (n)**: every Store holding a Copy, as today. A Device's Vault counts. It is a Store on that Device's disk, and the Planner, `fri status` and Remove download (ADR 0017) already count it. A Version passing through transit packs (ADR 0021) is never in the Vault and never counts there.
- **Offsite (k)**: Copies in offsite Stores (`StoreKind::offsite`, today Proton Drive), each Store once. So `--offsite 2` needs two offsite Stores, such as each Device's Proton folder.
- **Kinds of media (m)**: each Store has one kind, from its Store kind:

  | Store | Kind of media |
  |---|---|
  | A Device's Vault | Device disk |
  | Local-disk Store (`fri store add <path>`) | external disk |
  | Proton Drive (later S3, Google Drive, iCloud) | cloud |

  A Version's media are the distinct kinds among the Stores holding it. Two Devices' Vaults are one kind, and a Vault plus Proton are two. Two Devices plus Proton meet 3-2-1 if every Version is in both Vaults and Proton.

  Chosen over the alternative of telling media apart by physical disk (a filesystem's id, each Device's disk being its own medium). That alternative would also catch a local-disk Store that is only a folder on the Vault's own disk, which counts as a second Copy today and fails with it. But FriDrive would need to detect disks on every platform, and record what it found in the Catalog, since other Devices plan and report by it. That changes `StoreAdded` for every older Device, and the sorts of failure 3-2-1 guards against are kinds of media, not single units. Instead, `fri store add <path>` warns when the folder is on the same filesystem as this Device's Vault: it counts as an external disk, yet it fails with this Device's disk. `fri status` repeats the warning for that Store.

### The command

```
fri rules --copies <n> [--media <m>] [--offsite [<k>]]
```

The flags come in any order. `--media` defaults to 1. `--offsite` alone means 1, so `fri rules --copies <n>` and `fri rules --copies <n> --offsite` mean what they mean today. `--offsite 0` is the same as leaving it out. These are refused, saying why:

- `--copies` below 1;
- `--media` below 1, above n, or above 3, the kinds FriDrive knows;
- `--offsite` above n.

`fri rules` shows the Rule as `Every Version keeps at least 3 Copies, on 2 kinds of media, 1 of them offsite`, leaving out any part at its smallest. The Rule is still one for the whole Library until Categories arrive.

### The Catalog record

`RuleSet` becomes `RuleSet { min_copies, media, offsite }`, with `media` and `offsite` counts. The newest Rule still replaces the older one, whole. The `rule` table gets a `media` column (default 1), and its `offsite` column, 0 or 1 today, becomes the count unchanged.

A Rule that today's encoding can say (`media` 1 and `offsite` 0 or 1) is written exactly as today, byte for byte, so older Devices read it and nothing changes for them. Any other Rule is written with a new form after `min_copies`: a byte 2, then `media` and `offsite` as u32s. An older Device cannot read that op (`Unreadable`), so it holds back that op and every later op of the Device that made it, until it is updated. `fri status` there already says the changes are held back because they cannot be read by this version of FriDrive. That is how every new kind of change has reached older Devices so far (ADR 0014), and it fails safe. An older Device keeps planning by the last Rule it could read, and since no Rule ever removes a Copy, nothing is lost meanwhile. When it sets such a Rule, `fri rules` says that Devices running an older FriDrive will hold back this Device's changes until they are updated.

### What `fri status` shows

The Rule line says whether it is met, and for each File short of it, which parts are short:

```
Rule:     Every Version keeps at least 3 Copies, on 2 kinds of media, 1 of them offsite (short for 2 Files)
  /home/u/Documents/a.pdf: 2 of 3 Copies; 1 of 2 kinds of media; 0 of 1 offsite
  /home/u/Documents/b.pdf: 3 of 3 Copies; 1 of 2 kinds of media
```

Only the parts that are short are listed after the Copies. Each Store line names its kind of media, as in `/media/backup (local disk, external disk)` or `/my-files/FriDrive (Proton Drive, cloud, offsite)`. When the Library's Stores cannot meet the Rule at all, `fri status` says so once, with what to add, rather than listing every File as short: `the Rule cannot be met: the Library's Stores are of 1 kind of media, it asks for 2; add an external disk (fri store add <path>) or Proton Drive (fri store add --proton)`. That covers too few Stores for n, too few kinds for m, and too few offsite Stores for k. It counts Stores of current Devices only, unplugged ones included.

### How the Planner meets all three

For each Version, the Planner works out what it is short of: `copies = n − held`, `offsite = k − offsite held`, `media = m − kinds held`. It is met when all three are 0. `Rule::missing` returns the most Copies it still needs: at least `copies` and `offsite`, and at least `media`, since each new kind needs a Copy. A move is picked from this Device's open Stores (reached now, not holding the Version, not refused for it), in the order the Stores were added. Each pick takes the first Store that does the most of what is still short:

1. an offsite Store while `offsite` is short (it also adds the cloud kind if that is new);
2. else a Store of a kind not held yet while `media` is short;
3. else any Store while `copies` is short.

After each pick it recounts and stops once all three are 0 or nothing open helps. With three kinds and a handful of Stores this picks no Store more than needed. Each Device still plans only for its own Stores, and Jobs make two Devices placing at once cost time at most (ADR 0006).

**Versions this Vault does not hold (the fetch path of #94).** A Device fetches a Version through transit packs (ADR 0021) when all of these hold:

- it lacks some part (copies, media or offsite);
- this Device has an open Store that would lessen that part;
- another current Device's Vault holds the Version;
- no current Device whose Vault holds it has a Store of its own, not holding it yet, that would lessen the same part.

Those Stores get fetch moves, as many as the part is short. Today's offsite case is the special case where the part is offsite. A Device holding the Version that has such a Store is left to place it itself, as now, even while that Store is unreached for a while.

**The Vault as a Store of last resort**: when a Version still lacks Copies after every fetch move above, and no Store of any current Device can take one, the Planner plans a Copy into this Device's Vault. This is a download kept and counted, as after `fri get`. So a Device's Vault may hold a Copy of another Device's Files, but only as a last resort, when no other Store can give that Copy. Without it, a Library of two Devices and one Proton Store cannot meet `--copies 3` for a File saved on the Device without Proton. That Device has nowhere else to put a third Copy, and the other Device may fetch it only to pass it through. A Copy the Rule needs is not "fetched only to put its offsite Copy" (#95), so this keeps to ADR 0021. Remove download stays refused for it while the Rule needs it (ADR 0017).

## Considered Options

- **Media by Store kind** (chosen): simple, the same on every Device, and the Catalog already holds everything needed. A folder on the Vault's own disk is miscounted, so `fri store add` and `fri status` warn about it.
- **Media by physical disk**: more exact, but needs disk detection per platform and a new Catalog record that older Devices cannot read. Each Device's own disk would count as a medium, which is not what 3-2-1 means by kinds.
- **The Vault as a Store of last resort** (chosen): a Copy the Rule needs and no other Store can give is kept in a Vault, so small Libraries can meet `--copies 3`.
- **No Vault of last resort**: such a Rule would be reported as cannot be met until another Store is added, though a Vault has room for the Copy.
- **The Vault does not count as a Copy**: closer to "only backups count", but it changes what every existing Rule means. With two Devices it would need three Stores beyond the Vaults for `--copies 3`.
- **A new op kind for the Rule instead of extending `RuleSet`**: older Devices hold it back all the same. Two ops would then each say the Rule, and which one wins would need a rule of its own.
- **Always write the new form**: simpler, but even `fri rules --copies 2 --offsite` would hold back every older Device.
- **Make older decoders skip unknown trailing bytes**: only helps Devices updated first, and a Device that silently applies half a Rule fails open.
