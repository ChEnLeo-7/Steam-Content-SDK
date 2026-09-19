# Conformance

The first conformance boundary is the Rust fixture suite:

```bash
./scripts/check.sh
```

It verifies deterministic Manifest models, path rejection, decoded chunk checksums, encryption and
compression limits, durable checkpoints, recovery, Range reads, cache behavior, runtime events,
and C ABI handle ownership. The ABI is preview and covers lifecycle/task/event polling and the
caller-owned preview stream read; raw Rust providers do not cross the boundary.

Cross-language wrappers are `preview` until clean sample package installation and runtime tests run
against a built ABI library on each target. The Android AAR/APK harness proves host/build/linkage
properties only when no physical device is connected.

Executable conformance source projects live under `test-sources/`, separated by platform and
language so tests never write into either WallHub source repository.
