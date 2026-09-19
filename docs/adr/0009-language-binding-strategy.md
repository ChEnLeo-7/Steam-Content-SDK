# ADR 0009: Language Binding Strategy

Status: proposed

## Decision

Bindings wrap the proven C ABI or high-level Rust API and contain no product behavior. Kotlin/Java,
C#, Node, and C++ packages will be added after ABI conformance; source stubs must not imply that a
prebuilt package or platform is already supported.
