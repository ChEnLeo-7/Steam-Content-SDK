# ADR 0008: C ABI Versioning

Status: accepted

## Decision

The C ABI uses `sc_` symbols, fixed-width integers, UTF-8 byte spans, opaque validated handles,
explicit release, caller-owned buffers, and ABI version negotiation. Rust panics are contained.
The ABI remains preview until the Rust content API has real use cases and conformance tests.

## Compatibility Policy

The exported symbol set and the `repr(C)` layouts are conformance-controlled. A minor ABI release
may add symbols, enum values, or fields only when existing callers remain source- and binary-
compatible; new struct fields must be appended and guarded by the negotiated minor version. Existing
symbols, field offsets, status widths, handle widths, ownership rules, and error-buffer semantics
must not change in a minor release. The source-controlled symbol list is an exact baseline for the
current release and must be updated deliberately for an additive minor release.

A major ABI release is required for removing or renaming a symbol, changing a signature, changing a
layout or field meaning, changing handle or status widths, or changing ownership/error contracts.
Major versions must not be silently accepted by an older caller. Compiler and runtime implementation
symbols are intentionally excluded from this policy; only deliberate `sc_*` exports are checked.
