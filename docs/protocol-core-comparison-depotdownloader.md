# DepotDownloader comparison

## Licence and method

`/tmp/DepotDownloader/LICENSE` is the GNU **GPL-2.0**; our workspace declares Apache-2.0 intent, so this is a
**behavioural-only** comparison and no implementation code is copied, translated, or proposed for porting.
Evidence is `path:line` on both sides, with the two reference trees abbreviated as `DD:` =
`/tmp/DepotDownloader/DepotDownloader/`, `SK2:` = `/tmp/steamkit2/SteamKit2/SteamKit2/` (DepotDownloader's
pinned `SteamKit2 3.4.0` dependency, where the CDN client, chunk crypto and ZIP reading actually live), and
`OURS:` = `/root/pi/Wallhub-Release-2.0/Steam Content SDK/`. Claims not backed by a line are marked
**(inference)**.

## 1. Manifest handling

**Theirs.** A manifest is fetched through the CDN client with a manifest request code cached for five minutes
(`DD:ContentDownloader.cs:818-826`, `DD:ContentDownloader.cs:840-847`), the response body is decompressed as a
single-entry ZIP (`SK2:Steam/CDN/Client.cs:142-148`) and its filenames are AES-decrypted with the depot key when
one was supplied (`SK2:Steam/CDN/Client.cs:166-170`, `SK2:Types/DepotManifest.cs:220-323`); the raw ZIP is
neither identity-checked against the requested depot/manifest nor checksum-verified by DepotDownloader itself
(`SK2:Steam/CDN/Client.cs:91-172`). The durable cache is keyed by depot id and manifest id in the file name,
`{depotId}_{manifestId}.manifest`, with a sidecar `{...}.manifest.sha` holding the SHA-1 of the file
(`DD:Util.cs:125-153`, `DD:Util.cs:193-206`). A cache read trusts the entry only when the sidecar SHA-1 equals
the file's SHA-1 (`DD:Util.cs:143-148`); a missing or mismatched sidecar is a miss and the manifest is
re-downloaded, while a decode failure *after* the sidecar matched is thrown out of the unguarded
`DepotManifest.LoadFromFile` call and aborts the depot (`DD:Util.cs:147`, `DD:Util.cs:174-190`). The cache has
no size bound, no entry-count bound and no eviction (`DD:Util.cs:193-206`).

**Ours.** The live path fetches through `CdnClient::fetch_manifest` (`OURS:crates/sc-content/src/account_session.rs:2549`),
parses the ZIP container with an explicit single-entry, CRC-32, method and path check
(`OURS:crates/sc-depot/src/lib.rs:2838-2966`), then decodes the envelope with the depot key and validates that
the document echoes the requested app/depot/manifest identity plus metadata consistency
(`OURS:crates/sc-depot/src/lib.rs:827-850`, `OURS:crates/sc-depot/src/lib.rs:1555-1595`). A decode failure is a
typed `DownloadedManifestError` carrying a redaction-safe reason word, not a silent miss
(`OURS:crates/sc-depot/src/lib.rs:1457-1517`, `OURS:crates/sc-content/src/account_session.rs:2583-2607`). The
durable cache exists as `ContentCache::load_manifest`/`store_manifest` keyed by
`(app_id, depot_id, manifest_id)` with a header SHA-1 over the payload and identity/kind checks on read
(`OURS:crates/sc-storage/src/lib.rs:303-307`, `OURS:crates/sc-storage/src/lib.rs:396-418`,
`OURS:crates/sc-storage/src/lib.rs:691-782`), but **no production code calls it** — the only callers are its
own tests (`OURS:crates/sc-storage/src/lib.rs:1600-1618`, `OURS:crates/sc-storage/src/lib.rs:1877-1910`), and the
live resolution re-fetches every time unless wrapped in the in-memory 300 s / 4-entry `CachedResolver`
(`OURS:crates/sc-content/src/resolution_cache.rs:17-27`).

**Verdict.** Ours parses and identity-checks far more strictly, but it throws away the durable cache it already
has while theirs caches every manifest to disk by name plus SHA-1.

**Change shape.** Wire `ContentCache` into the production resolution ahead of the network fetch, storing the
**raw CDN container** (still-encrypted filenames) so a link failure for the same identity and manifest is served
locally without pinning any key-applied form. A correct cache wiring must, before trusting bytes: (a) re-run
`extract_manifest_container` + `decode_content_manifest_envelope_with_key` with the live limits and the
*current* depot key, (b) confirm the decoded app/depot/manifest identity equals the requested key rather than
only the storage header's copy, (c) treat the storage SHA-1 as integrity only — never authenticity or
authorization — and (d) evict on any decode failure and report it as a typed manifest stage failure, not as a
silent miss.

## 2. Depot key / chunk decryption

**Theirs.** The depot key is not derived locally: it is requested from Steam and stored only when the result is
`OK` (`DD:Steam3Session.cs:240-255`), with the 32-byte length assumed from the SteamKit type
(`SK2:Steam/CDN/DepotChunk.cs:37`). A chunk's IV is the payload's first 16 bytes decrypted with AES-256-ECB and
the payload's remainder is AES-256-CBC/PKCS#7 under that same depot key
(`SK2:Steam/CDN/DepotChunk.cs:39-55`); the decrypted bytes are then sniffed for `VSZa`/`VZa`/`PK\x03\x04`,
decompressed with checksum verification disabled, checked for the manifest's uncompressed length, and finally
Adler-32 compared against the manifest checksum (`SK2:Steam/CDN/DepotChunk.cs:62-96`). Before that, the HTTP
`Content-Length` is compared against the chunk's compressed length
(`SK2:Steam/CDN/Client.cs:255-274`); an unrecognized compression magic is a hard refusal
(`SK2:Steam/CDN/DepotChunk.cs:76-79`). Manifest filenames use the same key and the same wrapped-IV/CBC scheme
(`SK2:Types/DepotManifest.cs:302-303`).

**Ours.** The depot key is likewise requested, but validated more strictly: eresult must be OK, the response's
depot id must equal the requested one, and the key must be exactly 32 bytes
(`OURS:crates/sc-protocol/src/async_client.rs:2804-2822`). `decrypt_chunk` derives the IV from the first 16
bytes with one AES-256 block decrypt, CBC-decrypts the block-aligned remainder and validates PKCS#7 padding
explicitly (`OURS:crates/sc-depot/src/lib.rs:2539-2582`); the decode then sniffs the same magics, decompresses,
and validates the Adler-32 over the decompressed payload
(`OURS:crates/sc-depot/src/lib.rs:2515-2537`). Extra checks theirs lacks: the decompressor's own declared
output size (`VZstd`/`VZip` footer) must equal the expected uncompressed size and trailing compressed data is
rejected (`OURS:crates/sc-depot/src/lib.rs:2630-2636`, `OURS:crates/sc-depot/src/lib.rs:2673`,
`OURS:crates/sc-depot/src/lib.rs:2696-2702`), and the engine path also compares the received payload length
to the manifest's compressed size before decoding (`OURS:crates/sc-depot/src/lib.rs:2458-2465`).

**Verdict.** Key derivation matches; ours validates more, with two named exceptions where it is looser.

**Change shape.** The less-strict spots are narrow: `decode_self_describing_chunk` (the decoding-source arm)
never consults `DecodeLimits.max_compressed_bytes` and never compares against the manifest's `compressed_size`
(`OURS:crates/sc-depot/src/lib.rs:2515-2537`), relying on the CDN client's expected-length check; and an
unrecognized magic falls through to "stored" rather than refusing as theirs does
(`OURS:crates/sc-depot/src/lib.rs:2523-2528`). Passing the compressed size and the compressed bound into that
function and turning the unknown-magic fallback into a typed error would close both without changing the ABI.

## 3. CDN client pool and parallelism

**Theirs.** The pool holds **one** `CDNClient` (one `HttpClient`) and a round-robin list of servers filtered to
`SteamCache`/`CDN` and the app's allowed ids, ordered by a per-host penalty then `WeightedLoad` and expanded by
`NumEntries` (`DD:CDNClientPool.cs:19-30`, `DD:CDNClientPool.cs:39-57`). `GetConnection` returns
`servers[nextServer % count]` and `nextServer` advances **only** when the current server is reported broken, so
all concurrent fetches share one host until one fails (`DD:CDNClientPool.cs:66-91`); the penalty table is read
but never written — the field exists and the write is a TODO (`DD:AccountSettingsStore.cs:20`,
`DD:CDNClientPool.cs:88`). Concurrency is `MaxDownloads`, default **8** (`DD:Program.cs:157`,
`DD:ContentDownloader.cs:967-985`), with a Lancache-detection branch that assigns 25 and is then unconditionally
overwritten by the same default 8 when `-max-downloads` is absent (reading of `DD:Program.cs:150-157`; not
runtime-verified); request timeout is 10 s and response-body timeout 60 s
(`SK2:Steam/CDN/Client.cs:26-30`). Retries are immediate, uncapped `do/while` loops: a 403 first tries a CDN
auth token, 401/403/404 abort, and every other status (including 429 and 5xx) is printed and retried with **no
delay or backoff** (`DD:ContentDownloader.cs:797-892`, `DD:ContentDownloader.cs:1247-1316`). A 3xx is invisible
to that classification because the default SteamKit HTTP client follows redirects automatically
(`SK2:Steam/SteamClient/Configuration/SteamConfigurationBuilder.cs:119-121`; inference that this is the shipped
configuration — DepotDownloader never installs its own factory for the CDN client,
`DD:CDNClientPool.cs:29`). Chunks are fetched without a `Range` header (`SK2:Steam/CDN/Client.cs:229-241`).

**Ours.** `MAX_LIVE_CLIENTS = 48` bounds *live clients*, not fetches: an idle client is reused, a fetch that
finds the budget spent waits, and each newly built client is told its ordinal so the builder rotates the
candidate order and spreads connections over the depot's hosts
(`OURS:crates/sc-content/src/cdn_chunk_source.rs:19`, `OURS:crates/sc-content/src/cdn_chunk_source.rs:100-145`,
`OURS:crates/sc-content/src/session_download.rs:487-510`). Selection is `(active, failures, rank, index)` with
rank from directory order, failures kept per client lifetime, and a plaintext sibling excluded for the whole
client once its HTTPS authority fails (`OURS:crates/sc-cdn/src/lib.rs:1179-1193`,
`OURS:crates/sc-cdn/src/lib.rs:1154-1176`); by contrast the directory is **not** reordered by reported load
(`OURS:crates/sc-cdn/src/lib.rs:541-574`), where theirs orders by penalty then weighted load. A 3xx is surfaced
as a candidate failure and classified transient (failover, then worth another outer pass)
(`OURS:crates/sc-cdn/src/lib.rs:1668-1671`, `OURS:crates/sc-cdn/src/lib.rs:1733-1743`), 5xx is
`TemporaryServer`/failover and 429 is `RateLimited` (`OURS:crates/sc-transport/src/lib.rs:1013-1043`), the outer
retry ceiling is `TRANSIENT_FETCH_ATTEMPTS = 3` and applies only to transient failures
(`OURS:crates/sc-download/src/lib.rs:46`, `OURS:crates/sc-download/src/lib.rs:897-921`). Timeouts are connect
10 s / headers 10 s / first byte 15 s / no-progress 30 s with a 64 KiB/s floor
(`OURS:crates/sc-transport/src/lib.rs:913-925`), the body limit is 64 MiB
(`OURS:crates/sc-transport/src/lib.rs:108`), and chunk fetches use `Range` and require a matching 206 by default
(`OURS:crates/sc-cdn/src/lib.rs:930-940`, `OURS:crates/sc-cdn/src/lib.rs:1330-1336`).

**Verdict.** Every default differs: theirs 8 concurrent fetches on one host through one shared client with no
retry bound or delay; ours up to 48 live clients, rotated hosts and a 3-attempt transient ceiling.

**Change shape.** For a phone on a flaky link ours is the better default: the rotated per-client candidate
order means a cold node does not stall every worker (theirs pins all 8 fetches to one host until it is marked
broken, `DD:CDNClientPool.cs:66-91`), the bounded transient retry stops a dead link from spinning (theirs has
no cap, `DD:ContentDownloader.cs:892`), and the 30 s no-progress deadline with a throughput floor recovers from a
half-open socket faster than a 60 s body timeout (`OURS:crates/sc-transport/src/lib.rs:919-922`,
`SK2:Steam/CDN/Client.cs:30`). Theirs is better in exactly one respect: it orders candidates by the directory's
own weighted load (`DD:CDNClientPool.cs:50`), which ours discards.

## 4. Retry / resume / partial state

**Theirs.** Persistent state is `depot.config` (a deflate-protobuf map of depot id to installed manifest id,
`DD:DepotConfigStore.cs:16`, `DD:DepotConfigStore.cs:32-59`), the cached manifests plus sidecars
(`DD:Util.cs:125-206`) and the `.DepotDownloader/staging` directory (`DD:ContentDownloader.cs:37`,
`DD:ContentDownloader.cs:915`). At the start of a depot the installed manifest id is written to an invalid
sentinel and saved immediately, so a crash forces a full verify on the next run
(`DD:ContentDownloader.cs:766-768`); downloaded chunks are written **directly into the final destination file**
pre-allocated to the file's total size, not into staging (`DD:ContentDownloader.cs:1058-1061`,
`DD:ContentDownloader.cs:1331-1338`), and staging is used only transiently while applying an old-to-new delta
(`DD:ContentDownloader.cs:1125-1151`). An existing destination file is trusted **without any byte verification**
when the previous manifest records the same file hash and `VerifyAll` is off
(`DD:ContentDownloader.cs:1071-1079`, `DD:ContentDownloader.cs:1176-1190`); otherwise every chunk's Adler-32 is
checked against the manifest (`DD:Util.cs:82-98`, `DD:ContentDownloader.cs:1173`) and matching chunk ids are
copied from the old bytes into the new file, re-downloading only mismatched chunks
(`DD:ContentDownloader.cs:1086-1152`).

**Ours.** State is a durable, checksummed, append-only `CheckpointJournal` whose records bind
app/depot/manifest plus the chunk's file index, chunk index, id, offset, sizes and checksum, with an
uncommitted torn tail detected and truncated at open (`OURS:crates/sc-storage/src/lib.rs:1015-1144`); chunks
are written to staging files and only atomically published after the whole file verifies
(`OURS:crates/sc-download/src/lib.rs:789-824`, `OURS:crates/sc-download/src/lib.rs:1007-1081`). A journal record
is trusted only when its identity matches the plan, its committed length equals the chunk's uncompressed size,
and the staged bytes at the offset actually Adler-hash to the manifest checksum
(`OURS:crates/sc-download/src/lib.rs:1628-1645`); a *whole* destination file is trusted only after a size check,
per-chunk Adler-32 and, when the manifest states one, a SHA-1 comparison
(`OURS:crates/sc-download/src/lib.rs:1648-1680`). A journal naming a different manifest is discarded and the run
starts clean, while a damaged journal is a typed error a host can reconcile
(`OURS:crates/sc-download/src/lib.rs:730-755`, `OURS:crates/sc-download/src/lib.rs:1148-1210`), and a durable
task registry indexes resumable tasks whose checkpoint files still exist
(`OURS:crates/sc-download/src/registry.rs:50-90`, `OURS:crates/sc-download/src/registry.rs:277-281`).

**Verdict.** Theirs makes a changed 50 GB update cheaper; ours makes an interrupted or updated 50 GB download
safer, and neither is a strict superset of the other.

**Change shape.** What theirs does better: on a manifest change it reuses chunks of the *existing destination*
by matching chunk ids and re-verifying each with Adler-32 (`DD:ContentDownloader.cs:1086-1152`), whereas ours
discards the journal on `CheckpointIdentityMismatch` and, because `verify_file_source` is all-or-nothing per file
(`OURS:crates/sc-download/src/lib.rs:794-812`), re-stages and re-downloads the entire file — a full 50 GB
re-transfer for a one-chunk update. Adopting chunk-id matching plus per-chunk Adler reuse across a manifest
change (journal always re-keyed to the new manifest) would close that, at the cost of trusting and re-verifying
destination bytes. What ours does better and should keep: the destination tree is never modified until a file
has fully verified and been published atomically, the resume record is identity-bound and torn-tail-safe, and a
replayed record can never apply stale bytes because it re-hashes them.

## 5. Progress, cancellation, and error surfacing

**Theirs.** Progress is a console ANSI bar driven by cumulative uncompressed bytes against a pre-computed total
with an indeterminate state during setup, plus a per-file percentage line (`DD:ContentDownloader.cs:704-747`,
`DD:ContentDownloader.cs:1371`, `DD:ContentDownloader.cs:1377`); there is no structured progress object.
Cancellation is a single `CancellationTokenSource` cancelled only on fatal conditions (no manifest request code,
an undownloadable manifest, a chunk with no server), and there is **no** SIGINT/`Console.CancelKeyPress`
handler anywhere, so a user interrupt kills the process (`DD:ContentDownloader.cs:708`,
`DD:ContentDownloader.cs:831`, `DD:ContentDownloader.cs:897`, `DD:ContentDownloader.cs:1321`). Error surfacing
is console text only, and the only distinction it draws is 401/403 ("Aborting") and 404 ("Aborting") versus
every other status or exception, which is printed and retried (`DD:ContentDownloader.cs:855-891`,
`DD:ContentDownloader.cs:1283-1315`).

**Ours.** The engine publishes a durable count after each checkpoint — `TaskEvent::ChunkProgress` and
`CheckpointCommitted` — and a host relay that runs after the journal append so displayed progress can never
exceed resumable progress (`OURS:crates/sc-download/src/lib.rs:992-1004`,
`OURS:crates/sc-content/src/session_download.rs:290-303`); `TaskControl` gives pause, resume and cancel that
stop at durable boundaries (`OURS:crates/sc-download/src/lib.rs:406-437`,
`OURS:crates/sc-download/src/lib.rs:860-866`). The classification is genuinely computed: `source_failure` maps
a CDN error to `Source` or `SourcePermanent` using `CdnError::is_transient`, and the engine retries only the
former (`OURS:crates/sc-content/src/cdn_chunk_source.rs:243-250`,
`OURS:crates/sc-download/src/lib.rs:897-921`). But that distinction is then erased on the way to the host:
`DownloadError::code()` maps **both** `Source` and `SourcePermanent` to `ErrorCode::CdnUnavailable`
(`OURS:crates/sc-download/src/lib.rs:1980-1982`), and `sdk_error()` builds the error with
`code.default_retry_advice()`, so a permanent 403/404 refusal is advertised as
`RetryAdvice::AfterDelay { 1000 ms }` — the host is told to retry exactly what the engine classified as
never-retryable (`OURS:crates/sc-download/src/lib.rs:1988-1990`, `OURS:crates/sc-types/src/lib.rs:379-390`). A
second path is looser still: the blanket `ChunkSource for CdnClient` impl maps every `CdnError` to
`DownloadError::Source`, discarding the classification entirely (`OURS:crates/sc-cdn/src/lib.rs:1849-1859`,
not on the composed session path — inference from the call sites found).

**Verdict.** Ours has the better machinery (durable progress, real pause/cancel, a computed transient flag) but
its published vocabulary throws the transient/permanent split away, and theirs has no split to begin with.

**Change shape.** Without adding ABI, a good vocabulary uses the families `ErrorCode` already declares: keep
transient transport as `CdnUnavailable`/`NetworkTimeout` with `AfterDelay`, map `SourcePermanent` to
`DepotAccessDenied` or `ManifestUnavailable` with `Never`, map proxy failures to `ProxyFailure`, and map
`DepotError::UnsupportedCompression` to `UnsupportedCompression` rather than to `ContentCorrupted`. The retry
decision then rides the existing `SdkError::retry` field, so a 404 stops being retried while a dropped socket
keeps its delay, and no new enum value or struct field is needed.

## 6. Memory behaviour

**Theirs.** Per concurrent chunk the process holds an `ArrayPool<byte>` buffer of the chunk's *uncompressed*
length plus, when decrypting, a second rented buffer of the *compressed* length
(`DD:ContentDownloader.cs:1243`, `SK2:Steam/CDN/Client.cs:295`), so in-flight memory is roughly
`MaxDownloads × (compressed + uncompressed)`. A full manifest response is also buffered whole: the body is
rented to `Content-Length` and a `MemoryStream`/`ZipArchive`/deserialized object are built over it
(`SK2:Steam/CDN/Client.cs:104-148`). There is **no byte cap** on the body size, no aggregate cap on in-flight
chunks, and no per-stage budget; the only bound is the concurrency number, default 8
(`DD:Program.cs:157`). Open destination files are one stream per file held for that file's chunks behind a
semaphore, closed when its last chunk completes (`DD:ContentDownloader.cs:1214-1219`,
`DD:ContentDownloader.cs:1350-1355`).

**Ours.** Three independent per-chunk stage budgets exist and are enforced before each fetch, decode and write
— network 64 MiB, decode 256 MiB, write 256 MiB (`OURS:crates/sc-download/src/lib.rs:369-385`,
`OURS:crates/sc-download/src/lib.rs:881-895`); the HTTP body limit is 64 MiB
(`OURS:crates/sc-transport/src/lib.rs:108`) and chunk decode limits add a 64 MiB compressed, 256 MiB
decompressed and 100 MiB zstd-window ceiling (`OURS:crates/sc-depot/src/lib.rs:2238-2256`). Peak network,
decode and write bytes are tracked (`OURS:crates/sc-download/src/lib.rs:931-961`). But the only aggregate bound
is the in-flight window: `chunk_concurrency` (host range 12–48, `OURS:crates/sc-content/src/cdn_chunk_source.rs:16-19`;
engine default 0 = serial, `OURS:crates/sc-content/src/composition.rs:71-74`) times per-chunk buffers, with
completed payloads held in the worker result map until the serial loop consumes them in plan order
(`OURS:crates/sc-download/src/lib.rs:1526-1541`) — so a slow head chunk can make the window's worth of
payloads resident with no byte ceiling.

**Verdict.** Theirs is bounded only by a count of 8; ours bounds each chunk tightly and tracks peaks but has no
aggregate byte cap when the host raises concurrency.

**Change shape.** Add an aggregate in-flight byte budget to `StageBudgets` and have `WaveProvider::dispatch`
refuse to start a fetch that would cross it (waiting for a result to drain instead), so a host's 48-chunk
setting cannot multiply a 64 MiB body limit by 48.

## 7. Test strategy

**Theirs.** DepotDownloader itself has **no test project at all** — CI only builds and publishes on four OSes
and two configurations, plus a weekly prerelease-SteamKit build
(`/tmp/DepotDownloader/.github/workflows/build.yml`, `/tmp/DepotDownloader/.github/workflows/sk2-ci.yml`), so its
behaviour is pinned by tests in the pinned dependency. Those tests use **real captured encoded depot chunks**
(embedded resources for a PKZip, a VZip/LZMA and a ZStd chunk) with the real depot keys and assert the SHA-1 of
the decompressed output (`SK2:Tests/DepotChunkFacts.cs:17-109`), and a fake HTTP handler asserting statuses
become typed exceptions for manifest and chunk paths (`SK2:Tests/CDNClientFacts.cs:16-56`). What they do not
have at all: loopback fault servers, concurrency assertions, or process/restart tests.

**Ours.** We have a loopback-only HTTP fault harness with deterministic `delayed-headers`,
`delayed-first-byte`, `body-stall`, `truncation`, `wrong-content-length`, `status`, `chunked` and `range` modes
and a self-test that serves every case (`OURS:test-sources/harness/http-fault/server.js:66-160`,
`OURS:test-sources/harness/http-fault/self-test.js:58`), a SIGKILL process-resume harness asserting the first
chunk is **not** re-fetched on resume and the output SHA-1 matches
(`OURS:test-sources/core/process-resume/harness/src/main.rs:99-124`), concurrency tests that assert observed
peak in-flight counts (`OURS:crates/sc-download/src/lib.rs:2362-2420`), and the 503/429 classification pinned in
the fault client (`OURS:test-sources/harness/http-fault/rust-client/src/main.rs:541-586`). What we do **not**
pin is a real captured chunk corpus: our chunk fixtures are generated by our own
`encrypt_chunk_for_fixture` (`OURS:crates/sc-depot/src/lib.rs:3441`) and the fixtures directory is empty apart
from a README (`OURS:test-sources/fixtures/README.md`), so a shared misreading of an envelope could pass
round-trip; there is also no golden *manifest* download container committed.

**Verdict.** Our fault-injection, restart and concurrency coverage is much broader, but theirs pins the one thing
we cannot: a real captured chunk of each compression family against an independently produced hash.

**Change shape.** The cheapest high-value technique to adopt is a small provenance-approved golden corpus of
**encoded** chunk bytes — one per envelope (`VZstd`, `VZip`, `PKZip`, stored) — with expected decompressed
SHA-256 values, produced by a generator that does **not** call the code under test. If committing real captures
is blocked by provenance, generate the envelopes with standard external tooling (a zstd/xz/zip writer in a
script) rather than with `encrypt_chunk_for_fixture`, which breaks the encode/decode-with-the-same-assumptions
loop at the same cost.

## Ranked recommendations

| rank | behaviour to adopt | value | risk | rough cost | our file it touches |
|---|---|---|---|---|---|
| 1 | Wire `ContentCache` into production resolution ahead of the fetch; store the raw encrypted container and re-run identity + envelope validation on load | High: removes a per-resolution manifest fetch | Medium: a wrong/stale entry must never be trusted | M | `crates/sc-content/src/account_session.rs` (resolve), `crates/sc-storage/src/lib.rs` |
| 2 | Stop collapsing `SourcePermanent` into `CdnUnavailable`; use existing `ErrorCode` families and the existing `SdkError::retry` field | High: a 403/404 stops being advertised as retryable | Low: an enum-mapping change, no ABI addition | S | `crates/sc-download/src/lib.rs` (`code`/`sdk_error`), `crates/sc-types/src/lib.rs` |
| 3 | Reorder candidates by the directory's reported load before runtime health, and persist a bad-host penalty across runs | Medium: fewer cold/stalled nodes first | Low: ordering only | M | `crates/sc-cdn/src/lib.rs`, `crates/sc-storage/src/lib.rs` |
| 4 | Add a provenance-approved golden encoded-chunk corpus per compression envelope with independently produced expected hashes | High: catches shared-assumption format bugs | Low with synthetic generation | S/M | `crates/sc-depot/src/lib.rs` tests, `test-sources/fixtures/` |
| 5 | Honour a server-requested retry delay and add a bounded jittered backoff for `RateLimited`/5xx instead of immediate re-attempts | Medium on flaky links | Low: timing only | S/M | `crates/sc-cdn/src/lib.rs` (fetch loop) |
| 6 | Reuse existing destination chunks by chunk-id + Adler-32 across a manifest change instead of re-staging whole files | High on large updates (50 GB) | Medium: must re-verify destination bytes | L | `crates/sc-download/src/lib.rs` (verify/publish path), `crates/sc-content/src/composition.rs` |
| 7 | Add an aggregate in-flight byte budget so host concurrency cannot multiply the per-chunk body limit | Medium on a phone | Low | M | `crates/sc-download/src/lib.rs` (`StageBudgets`/`WaveProvider`) |

## Deliberate differences to keep

- **Do not auto-follow redirects the way theirs does.** Theirs never sees a 3xx because the default SteamKit
  HTTP client follows redirects (`SK2:Steam/SteamClient/Configuration/SteamConfigurationBuilder.cs:119-121`);
  ours surfaces it as a candidate failure, marks it transient, and excludes a plaintext sibling after its HTTPS
  authority fails (`OURS:crates/sc-cdn/src/lib.rs:1733-1743`, `OURS:crates/sc-cdn/src/lib.rs:1164-1176`) — that
  exclusion is what stops a TLS failure being "fixed" by a cleartext downgrade to the same host.
- **Do not trust an existing file on a manifest hash alone.** Theirs skips all byte verification when the old
  manifest's `FileHash` equals the new one (`DD:ContentDownloader.cs:1077-1079`); ours re-hashes
  (`OURS:crates/sc-download/src/lib.rs:1648-1680`). The cheap trust is what lets a stale or mis-copied file
  survive a manifest refresh.
- **Do not adopt their retry loop shape.** An uncapped, delay-free `do/while`
  (`DD:ContentDownloader.cs:892`, `DD:ContentDownloader.cs:1316`) against a dead link spins; our
  `TRANSIENT_FETCH_ATTEMPTS` bound is what keeps the outer retry the host's decision
  (`OURS:crates/sc-download/src/lib.rs:46`).
- **Do not adopt a single installed-manifest-id file per depot.** `DepotConfigStore` keys resume state by depot
  id alone (`DD:DepotConfigStore.cs:16`); our journal binds the manifest id and every chunk field
  (`OURS:crates/sc-storage/src/lib.rs:1015-1028`), which is what prevents a stale record being applied to a
  different manifest of the same depot.
- **Do not write into the destination path mid-download.** Theirs pre-allocates and writes chunks directly at
  the final path (`DD:ContentDownloader.cs:1058-1061`, `DD:ContentDownloader.cs:1331-1338`); ours keeps the
  destination untouched until a verified atomic publish (`OURS:crates/sc-download/src/lib.rs:1007-1081`), which
  is the only reason an interrupted update cannot leave a half-new tree.
- **Do not collapse to one shared CDN client.** Theirs has one `Client` for every fetch
  (`DD:CDNClientPool.cs:19-30`); our pool exists precisely because one client behind one lock serialized the
  engine and let one stalled TLS read stop all workers (`OURS:crates/sc-content/src/cdn_chunk_source.rs:36-41`).

## What I could not establish

- Whether DepotDownloader's shipped CDN `HttpClient` really follows 3xx responses: inferred from SteamKit2's
  `DefaultHttpClientFactory` building a bare `new HttpClient()`
  (`SK2:Steam/SteamClient/Configuration/SteamConfigurationBuilder.cs:119-121`) and from DepotDownloader not
  installing a CDN factory (`DD:CDNClientPool.cs:29`); not run.
- Whether any production caller uses the blanket `ChunkSource for CdnClient` impl that erases the
  transient/permanent classification (`OURS:crates/sc-cdn/src/lib.rs:1849-1859`); the call sites I found are
  tests/harnesses, but the crate is public. **(inference)**
- DepotDownloader's real resident-set ceiling: `ArrayPool<byte>` keeps rented buffers alive beyond one chunk
  (`DD:ContentDownloader.cs:1243`, `SK2:Steam/CDN/Client.cs:295`), so the process may hold more than
  `MaxDownloads ×` the chunk size; I did not measure it.
- Whether the Lancache branch's 25 is genuinely dead in every build, or whether `GetParameter` is ever reached
  with a different default; I only read the two assignments (`DD:Program.cs:150-157`).
- Whether .NET's `ZipArchive` verifies the manifest entry CRC on every supported runtime — SteamKit2 does not
  check it explicitly (`SK2:Steam/CDN/Client.cs:142-148`), whereas ours checks the container CRC by hand
  (`OURS:crates/sc-depot/src/lib.rs:2960-2966`). **(inference)**
- Whether a real captured chunk corpus may be committed at all under our provenance policy
  (`OURS:test-sources/fixtures/README.md`); that is an owner decision and is not established here.
- How large DepotDownloader's unbounded manifest cache grows on a real install; there is no eviction path to
  bound it (`DD:Util.cs:193-206`).
