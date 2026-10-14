# Binding Workspace

All checked-in bindings are **Preview**, unpublished, and unsupported. The authoritative target matrix, language conventions, ownership/error rules, and known completeness gaps are in [`../docs/PUBLIC_API_AND_BINDING_GUIDELINES.md`](../docs/PUBLIC_API_AND_BINDING_GUIDELINES.md). Exact machine declarations come from `sc-content-ffi` and `cpp/include/sc/steam_content.h`.

Run:

```bash
./scripts/check-bindings.sh
```

The check builds the native producer and available binding artifacts, then tests clean C, C++, .NET, Node, and conditional Java consumers under `target/bindings-clean/`. A skipped Java/AAR toolchain is a skip, not a pass. Clean local consumption does not establish registry installation, complete family parity, live Steam behavior, or supported status.

The source-controlled mechanical ledger is [`../test-sources/native/abi/interface-ledger.json`](../test-sources/native/abi/interface-ledger.json). `check-interface-ledger.py`, invoked by `check-abi.sh`, verifies ABI version, the 94-symbol declaration/export ledger, every versioned C struct and `struct_size` prefix, all 272 public constants, explicit acquire/release ownership for all six handle types, and all 94 public symbols assigned exactly once across ten families whose binding status/owner matrix is derived from each binding's referenced native entry points. A mechanically `complete` row means those family entry points are represented in source; it is not runtime, live, package, or support evidence.

Current baseline summary:

- C is the broadest non-Rust surface; C++ provides a narrower RAII wrapper.
- Kotlin/JNI is the most complete language adapter; current family gaps remain explicitly `partial` in the mechanical ledger.
- Node covers principal WallHub families but misses parts of later ABI additions.
- .NET is an early lifecycle/event/preview-stream subset; v1.0 requires a complete high-level and SteamKit-style low-level NuGet interface.
- Java is currently compile-surface evidence from the AAR, not independent runtime support.

Consumers of staged/public packages must never need a Rust toolchain. Bindings translate language conventions only and must not implement Steam/content policy.
