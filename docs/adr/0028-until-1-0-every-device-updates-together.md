# Until 1.0, every Device updates together

Status: Accepted, 2026-12-18. Arjun decided it while #197 was being fixed: until FriDrive 1.0, all of a Library's Devices are updated together, and formats may change.

## Context

Every change to the Catalog so far was shaped so that a Device running an older FriDrive keeps working beside newer ones: a new kind of op that older Devices hold back as unreadable (ADR 0014, 0022, 0024), Rules written in the old form whenever the old form can say them, `fri` warning that older Devices will hold back changes. Each costs design time, code paths kept for one release, and words in every ADR. Before 1.0 FriDrive has no users whose Devices update one at a time.

## Decision

Until 1.0, every Device of a Library runs the same FriDrive: they are updated together. A change may add a kind of op, a column or a field, or change what an op means, without any fallback for an older Agent and without `fri` warning about one. A Device that runs an older FriDrive anyway still fails safe as before: it holds back the ops it cannot read, and everything after them from the same Device.

Formats may change before 1.0 too: a Catalog is built again from its log when its tables change, as before. What a Library already holds is never lost for it: its keys, its Catalog and its log stay as they are.

## Effects

- New work adds no "older Agent" paths. Those already written stay until they are in the way; they need not be kept up.
- From 1.0, Devices updating one at a time is to be decided again, with the format frozen from then on.
