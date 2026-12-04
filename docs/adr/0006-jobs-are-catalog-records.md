# Jobs are leased Catalog records, not a separate queue

Heavy work (reading scans, embeddings, duplicate proofs, uploads) is recorded as Jobs in the Catalog with a lease: a Device claims a Job, and the claim expires if that Device disappears. Jobs therefore sync between Devices like any other record, and we avoid running a second replicated system for the queue. Two Devices can occasionally do the same Job after a lease race; every Job is safe to repeat, so that only costs time.
