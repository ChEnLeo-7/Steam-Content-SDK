# ADR 0006: Storage and Checkpoint Format

Status: accepted

## Decision

Use app-private random-access staging, a versioned length-prefixed checkpoint journal, and atomic
replacement for publication. A checkpoint identity includes App, Depot, Manifest, file, and Chunk
metadata. Checkpoints are advisory until the durability boundary has been crossed.
