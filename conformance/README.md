# Conformance

The canonical gate is:

```bash
./scripts/check.sh
```

The complete current command/evidence matrix is maintained in [`../docs/TECH_STACK.md`](../docs/TECH_STACK.md). Native ABI and clean binding consumers are checked with:

```bash
./scripts/check-c.sh
./scripts/check-bindings.sh
```

Conformance covers the interfaces implemented by the tested artifact: protocol/data invariants, durability/recovery, lifecycle, handles, structs, ordinals, symbols, caller buffers, redaction, binding ownership, and selected runtime behavior. It does not turn a Preview surface into a supported package, and a build/host check does not substitute for live Steam or physical-device evidence.

Executable conformance source stays under `test-sources/`, separated by platform/language. Tests may write only to temporary directories, this SDK's `target/`, or ignored `artifacts/`; they must never modify either WallHub source repository.
