# Catalog Copies grow by padded changes

A Catalog Copy is the whole Catalog once, then each round's changes as packs of their own, so a change costs the size of the change and not the size of the Catalog. Putting the whole Catalog every round costs uploads in proportion to the Catalog on every Device, which is too much once Catalogs are large or uploads are slow or counted (Proton). The whole Copy is put again once the changes would take more room than it, when the Agent starts, after a failed put, and when reading the Copy back (at most once an hour per Store) finds part of it gone or damaged. That keeps what is stored and what recovery reads to about twice the Catalog, and a damaged change from hiding later changes for long.

Each part is padded to sizes a quarter apart, with 64 KB the smallest. It goes out on the same schedule as before: no sooner than the next multiple of the Catalog wait after a change, never per save. ADR 0005 batches small Versions into packs so a Store cannot see file sizes or counts. A Copy put whole only showed roughly how large the Catalog is. A change's size now also shows roughly how much the Catalog changed in one window once that is over 64 KB, about 300 changes, including deletes and moves, which pack uploads do not show. A single save, or a few, stays hidden under 64 KB, and the Store still learns nothing about which Files changed. That is accepted.

## Considered Options

- **Put the whole Copy every round**: what FriDrive did; it leaks only the Catalog's rough size, but each round costs the whole Catalog.
- **Pad every change to the whole Copy's size**: shows nothing more than before, and costs as much as before.
- **No smallest size**: each change's size would show how many changes a window held, down to a single save.
