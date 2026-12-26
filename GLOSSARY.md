# FriDrive

FriDrive makes all of one person's devices act as one place for their files: it keeps enough encrypted copies, removes proven duplicates, keeps history and files paperwork on its own.

## Ownership

**Library**:
Everything one person keeps in FriDrive: their **Files**, **Devices**, **Rules** and history.
_Avoid_: account, vault, collection

**Space**:
A shared area created from a **Library**, with **Members** who each hold a role (owner, editor, viewer).
_Avoid_: shared folder, team, group

**Member**:
A person with a role in a **Space**.
_Avoid_: collaborator, user

**Device**:
A computer, phone or server that has been approved into a **Library**. Its _name_ is what the person calls it, shown on every **Device**: its host name until renamed. Every call names it by its key.
_Avoid_: node, peer, machine, client; hostname or label for its name

**Agent**:
The one FriDrive program running on a **Device**; the app, the command line and the **Drive** all go through it.
_Avoid_: daemon, engine, core, service

**Drive**:
How a **Library** appears in a **Device**'s file browser (Finder, Files, Nautilus).
_Avoid_: library drive, mount, virtual library

**Store**:
A place that holds encrypted **Copies**: a **Device**'s disk, Proton Drive, S3 or a NAS, Google Drive, the iCloud folder. One place is one **Store**, reached by the **Device** that added it. A **Store** gone for good is _retired_: it no longer counts, and its **Copies** are recorded lost (ADR 0024).
_Avoid_: backend, remote, target, destination

**Source**:
A place FriDrive reads originals from: a folder, Apple Photos, Paperless, mail, iCloud.
_Avoid_: backend, origin, integration

**Copy**:
A **Version** held encrypted in a **Store**; only **Copies** count toward a **Rule**'s minimum. Originals in a **Source** never count. A **Copy** in a **Store** that is not a **Device**'s Vault _waits_ until that **Store** holds the Catalog Copy that reads it without the **Device** that put it; only then does it _count_ (#197). It waits again while it _cannot be checked_: another **Device**'s Catalog Copy there, which alone could tell whether its packs are there, does not read (#360). A **Copy** in a **Store** whose **Device** was removed does not count until another **Device** takes the **Store** over. A **Version** with no **Copy** that a **Device** of the **Library** reaches is _out of reach_: it does not wait, as nothing makes its **Copies** again until the place that holds one is added or the file is saved again.
_Avoid_: replica, backup, duplicate; unmapped or confirmed Copy for one that waits or counts

**Kind of media**:
The sort of **Store** a **Copy** is on, counted by the **Rule**: Device disk (a **Device**'s Vault), external disk, or cloud. Fixed by the kind of **Store**, except a local-disk **Store** on its **Device**'s own disk, which is a Device disk as its Vault is (its **Device** records it), and S3 or a NAS, whose kind of media and whether it is offsite the user states when adding it.
_Avoid_: medium type, storage class

**Link**:
How two **Devices** reach each other: directly, through a relay, or through a **Store** used as a mailbox.
_Avoid_: connection, transport, channel

**Recovery phrase**:
The 24 words that rebuild a **Library** when every **Device** is lost.
_Avoid_: seed, backup key, master password

## Files

**File**:
Something in the **Library** with an identity that survives renames and moves.
_Avoid_: item, object, document (unless it is one)

**Version**:
One unchangeable state of a **File**.
_Avoid_: revision, snapshot

**Category**:
The kind of **File**, such as Tax or Photos, that decides its **Rule** and where it is filed.
_Avoid_: type, class, tag

**Rule**:
The settings a **Category** or **Space** gives its **Files**: how many **Copies**, on how many **Kinds of media**, how many of them offsite, and how long **Versions** are kept.
_Avoid_: policy, placement rule, copy rule

**Placeholder**:
A **File** shown on a **Device** whose contents are not downloaded there.
_Avoid_: stub, cloud file, dehydrated file

**Pin**:
A mark that keeps a **File** downloaded on a **Device**.
_Avoid_: keep offline, favourite

## Organising

**Managed area**:
The only part of the **Library** that FriDrive renames and files on its own.
_Avoid_: organised folder, inbox folder

**Inbox location**:
A place, such as Downloads or a scanner folder, whose new **Files** flow into the **Managed area**.
_Avoid_: drop folder, watch folder

**Filing**:
Giving a **File** its **Category**, sender, date and subject, then its name and place in the **Managed area**.
_Avoid_: classification, sorting, tagging

**Job**:
A piece of heavy work, such as reading a scan or proving two **Files** equal, that one **Device** claims and does for the whole **Library**.
_Avoid_: task, work item, queue entry

## Duplicates and safety

**Merge**:
Keeping one stored copy of two **Files** proven equivalent; the other location becomes a **Placeholder**.
_Avoid_: dedupe, collapse, delete duplicate

**Outcome**:
The result of comparing two **Files**: identical, same content, different or unprovable.
_Avoid_: match score, verdict

**Review queue**:
The questions FriDrive could not settle on its own; nothing waits on them.
_Avoid_: inbox, to-do, approvals

**Alert**:
Something FriDrive tells the person at once because data is at risk, such as a **Store** that has failed for over a day.
_Avoid_: notification, warning, alarm

**Action**:
Something FriDrive did on its own, such as a **Filing** or a **Merge**; only **Actions** can be undone, your own edits go through **Versions** and the **Trash**.
_Avoid_: event, operation, change

**Undo window**:
The 30 days during which any **Action** can be reversed.
_Avoid_: grace period, retention

**Trash**:
Where deleted **Files** stay for 30 days before they are gone from every **Device**.
_Avoid_: bin, recycle bin, deleted items
