# ADR 0022: Chunk Content Primitives In The C ABI

Status: accepted (local-development Android integration slice)

## Context

`docs/UNIFIED_WALLHUB_BACKEND_ROADMAP.md` Stage 6 requires the Rust core to expose high-level commands
before Stage 7 can migrate WallHub for Android, and `docs/adr/0020` records that the Android product keeps its
existing repository interfaces while an opt-in SDK backend is added behind them.

The C ABI today exposes only runtime lifecycle and a preview stream: engine create/start/state/close/release,
a placeholder `sc_task_create`, `sc_event_poll`, `sc_last_error_message`, handle release, and
`sc_stream_preview_*` over caller-supplied bytes. `bindings/kotlin` wraps exactly that. Nothing in the AAR can
perform Steam content work, so no Android adapter can be written against it yet.

WallHub for Android already has the seam this slice needs. `core/model/DepotDownloader.kt` declares
`verifyChunk(data, expectedChecksum)`, `decodeChunk(spec, encrypted, depotKey)` and
`downloadAndDecodeChunk(url, depotKey, spec)` plus a capability set
{`CHUNK_DOWNLOAD`, `CHUNK_VERIFICATION`, `CHUNK_DECODE`, `MANIFEST_RESOLUTION`}; its only bound implementation
is `HybridDepotDownloader` over the application-local `wallhub-rust` crate, which hand-implements Steam's
Adler-32 variant, the depot chunk AES-CBC envelope, and the VZip/VZstd containers. The dashboard core already
owns the same behavior - `sc_depot::decrypt_chunk_payload`, `sc_depot::decode_chunk_auto`,
`sc_depot::chunk_checksum` - with live evidence (a permitted manifest's 64 chunks decoded, `crc` matched 64,
mismatched 0) and a much wider decode model (Zstandard, LZMA/VZip, stored PKZIP, stored, bounded windows).

Two implementations of one Steam rule is exactly the duplication Stage 7 and Stage 9 exist to remove, and the
narrow `DepotDownloader` seam lets the first real Android slice land without touching product semantics.

## Decision

Add three functions to the C ABI. They are pure computation: no network, no credentials, no session, no
handles, no persistent state. All three take caller-owned buffers and report through the existing `sc_status`
contract.

```c
SC_API sc_status sc_chunk_checksum(const uint8_t* data, size_t length, uint32_t* out_checksum);
SC_API sc_status sc_chunk_verify(const uint8_t* data, size_t length, uint32_t expected_checksum,
                                 uint8_t* out_matches);
SC_API sc_status sc_chunk_decode(const uint8_t* encrypted, size_t length,
                                 const uint8_t* key, size_t key_length,
                                 uint32_t expected_checksum, uint32_t uncompressed_length,
                                 uint8_t* out, size_t out_capacity, size_t* out_length);
```

- `sc_chunk_checksum` returns Steam's Adler-32 variant of the supplied bytes, the function a manifest chunk
  states for its **decompressed** payload. A caller that holds a decoded buffer compares with one rule instead
  of reimplementing the variant.
- `sc_chunk_verify` reports whether the supplied bytes already match `expected_checksum`. It never decodes and
  never writes to `out_matches` on failure; the value is `1` for a match and `0` for a mismatch.
- `sc_chunk_decode` decrypts (when `key_length` is 32) and decompresses a chunk payload, auto-detecting the
  container from the decrypted first four bytes - `VSZa` Zstandard, `VZa` LZMA/VZip, `PK\x03\x04` stored
  PKZIP, otherwise stored - then requires the decompressed bytes to hash to `expected_checksum` and to be
  exactly `uncompressed_length` long. `key_length` must be 0 or 32; any other value is
  `SC_STATUS_INVALID_ARGUMENT`. Output is written only on success.
- A too-small `out` returns the new status `SC_STATUS_BUFFER_TOO_SMALL` (value 8) and sets `*out_length` to
  the required length, so a caller can retry without a second decode pass.
- Decode limits are the `sc_depot::DecodeLimits` defaults (64 MiB compressed, 256 MiB decompressed, 100 MiB
  Zstandard window, 8 MiB LZMA dictionary, one ZIP entry). They are fixed in this release; exposing them
  later is an additive change.

Versioning follows `docs/adr/0008`: this is an additive minor release, `SC_ABI_MAJOR` stays 0 and
`SC_ABI_MINOR` becomes 2. `test-sources/native/abi/public-symbols.txt` is updated deliberately in the same
change, and existing symbols, layouts, ownership, and error semantics are untouched.

## Why This And Not More

Session logon, content resolution, download control, Range streaming, and Workshop commands are the eventual
Stage 6 surface, but each needs new handles, event kinds, ownership rules, and redaction decisions. Landing
them together would produce an ABI designed before any Android caller exercised it. This slice deliberately
ships the one capability whose Android seam, semantics, and live evidence already exist, so the AAR, the
device harness, and the opt-in/adapter/parity machinery can be proven on real hardware first.

`downloadAndDecodeChunk` is not a new ABI function: the host already owns HTTP transport and CDN authorization
through `sc-cdn` and `SteamContentTransfer`, and the seam lets an adapter fetch bytes with the application's
existing HTTP path and then call `sc_chunk_decode`. Keeping network IO out of this release also keeps the
Android trust/proxy integration out of the first parity comparison.

## Consequences

- `bindings/cpp/include/sc/steam_content.h`, the C++ RAII wrapper, the C layout/runtime conformance sources,
  `test-sources/native/abi/public-symbols.txt`, the JNI bridge `bindings/android/src/main/c/sc_content_jni.c`,
  and `bindings/kotlin` gain the three functions plus tests.
- `docs/IMPLEMENTATION_TODO.md` Phase 10 "define version negotiation, ownership, thread safety, events, and
  buffers" stays open: this release fixes the buffer/ownership rule for one family of functions and does not
  yet negotiate per-struct minor versions.
- WallHub for Android gains an opt-in SDK `DepotDownloader` implementation and an A/B comparison against
  `wallhub-rust` for identical chunk inputs. `wallhub-rust` is not deleted until that comparison passes on
  device, per `docs/adr/0020`.
- AAR `minSdk` must match the Android product's `minSdk` (26) for manifest merging; the Rust core and the
  Kotlin wrapper use no API-31-only facility, and the NDK target API level follows the same value.

## Evidence Required

1. `./scripts/check.sh`, `./scripts/check-abi.sh`, `./scripts/check-bindings.sh` pass with the updated symbol
   allowlist.
2. `./scripts/check-android-aar.sh` builds the AAR and `./scripts/check-android-aar-device.sh` runs the
   conformance package on the connected ARM64 device.
3. The Android adapter produces byte-identical output and identical checksums to `wallhub-rust` for the same
   encrypted chunk, depot key, checksum, and uncompressed length, on device.
