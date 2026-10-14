# Binding Workspace

All checked-in bindings are **Preview**, unpublished, and unsupported. The authoritative target matrix, language conventions, ownership/error rules, and known completeness gaps are in [`../docs/PUBLIC_API_AND_BINDING_GUIDELINES.md`](../docs/PUBLIC_API_AND_BINDING_GUIDELINES.md). Exact machine declarations come from `sc-content-ffi` and `cpp/include/sc/steam_content.h`.

Run:

```bash
./scripts/check-bindings.sh
```

The check builds the native producer and available binding artifacts, then tests clean C, C++, .NET, Node, and conditional Java consumers under `target/bindings-clean/`. A skipped Java/AAR toolchain is a skip, not a pass. Clean local consumption does not establish registry installation, complete family parity, live Steam behavior, or supported status.

Current baseline summary:

- C is the broadest non-Rust surface; C++ provides a narrower RAII wrapper.
- Kotlin/JNI is the most complete language adapter but still requires a mechanical ABI ledger.
- Node covers principal WallHub families but misses parts of later ABI additions.
- .NET is an early lifecycle/event/preview-stream subset; v1.0 requires a complete high-level and SteamKit-style low-level NuGet interface.
- Java is currently compile-surface evidence from the AAR, not independent runtime support.

Consumers of staged/public packages must never need a Rust toolchain. Bindings translate language conventions only and must not implement Steam/content policy.
