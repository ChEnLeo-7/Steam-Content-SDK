# SteamKit2 comparison

## Licence and method

SteamKit2 at `/tmp/SteamKit` (HEAD `84c990c`) is GNU **LGPL-2.1** (`/tmp/SteamKit/LICENSE:1`), while this
SDK declares Apache-2.0 intent, so nothing here is copied, translated, or proposed as a port of their code:
only behaviour, structure, algorithms, defaults, invariants and test strategy are compared, with our side read
at HEAD `321b0b5` and every recommendation written as a behaviour for our own implementation to satisfy.
The sides read are ours `crates/sc-protocol`, `crates/sc-session`, `crates/sc-transport`, `crates/sc-proto`
(skimmed), `crates/sc-services/src/content_access.rs` and the host-scheduled session in
`crates/sc-content/src/account_session.rs`, against theirs `Networking/Steam3/`, `Steam/Discovery/`,
`Steam/Authentication/`, `Base/`, `Steam/CMClient.cs`, `Steam/SteamClient/`, `Types/JobID.cs` and
`SteamKit2/Tests/`.

## 1. Connection lifecycle

**Theirs.** Death is detected by the socket loop, not by a liveness policy: a read/poll exception, EOF or a
failed `ReadPacket` breaks `NetLoop` and raises `Disconnected` (`Networking/Steam3/TcpConnection.cs:222-280`,
`:256-260`, `:273-279`), and the WebSocket path disconnects on any receive exception or Close frame
(`Networking/Steam3/WebSocketContext.cs:69-82`, `:193-196`). There is **no automatic reconnect and no
reconnect schedule** — the type documents that the caller must call `Connect` again after the disconnect
callback (`Steam/CMClient.cs:157-169`), and `Connect` itself is a single attempt against one record
(`Steam/CMClient.cs:170-239`, `:227`). Liveness while connected is a heartbeat the client sends only when the
server told it to, on the interval from the logon response (`Steam/CMClient.cs:151-154`, `:594-599`). Per-server
state is one nullable timestamp plus a Good/Bad mark: connectivity success marks Good, an unexpected
disconnect or a `TryAnotherCM`/`ServiceUnavailable` logon result marks Bad, and Bad is forgotten after five
minutes (`Steam/Discovery/SmartCMServerList.cs:33-45`, `:205-229`, `:317-339`; `Steam/CMClient.cs:445`,
`:470-474`, `:601-607`).

**Ours.** Death comes from a heartbeat decision over injected monotonic time — no send inside the interval and
no receive inside the timeout is `TimedOut` (`crates/sc-session/src/lib.rs:274-295`), and the async client holds
its own 30 s/90 s policy derived from the server's `heartbeat_seconds` when the host did not set one
(`crates/sc-protocol/src/async_client.rs:605-628`; `crates/sc-content/src/account_session.rs:756-775`).
Reconnect is a bounded, jittered, caller-driven schedule — 8 attempts, 1 s doubling to a 60 s ceiling, with an
injected jitter basis so tests are deterministic (`crates/sc-session/src/lib.rs:222-264`) — and the host owns
when it runs (`docs/adr/0025-session-family-and-bootstrap.md:80-81`,
`crates/sc-content/src/account_session.rs:3878-3937`, `:4044-4072`). Per-candidate state is richer: a failure
count, a permanent-exclusion flag, and a monotonic cooldown deadline with exponential backoff
(`crates/sc-protocol/src/lib.rs:697-718`, `:882-927`). Our connection state is not a shared object the upper
layers read: the content-access seam inverts it into a typed provider failure carrying its own stage enum
(`crates/sc-services/src/content_access.rs:66-76`, `:193-204`, `:342-361`), so no consumer can reach into the
socket.

**Verdict.** worth adopting.

**Change shape.** Give a protocol-class failure a time-bounded penalty instead of a permanent exclusion, or add
a caller-visible reset so a fresh directory refresh restores a candidate; today `InvalidEnvelope`,
`ProtocolRejected` and `RequiresCallerAction` exclude a candidate for the lifetime of the discovery object
(`crates/sc-protocol/src/lib.rs:894-899`) and an excluded candidate is never offered again
(`:863-871`, `crates/sc-protocol/src/async_client.rs:979-981`), so one bad handshake removes a good endpoint
until the process restarts. Keep the exclusion itself for a genuine protocol mismatch — it is the fail-closed
answer — but bound it and expose the re-consideration.

## 2. Server selection

**Theirs.** Candidates come from the Steam Directory Web API (`ISteamDirectory/GetCMListForConnect` with a
`cellid`), tagged by the response's `type` field, or from a pluggable provider list, with two hardcoded
hostnames as last resort (`Steam/WebAPI/SteamDirectory.cs:44-62`, `:67-95`; `Steam/Discovery/SmartCMServerList.cs:58-71`,
`:122-200`). Freshness is wall-clock: the directory response is reused for seven days and the bad-server memory
is five minutes, both measured with `DateTime.UtcNow` (`Steam/Discovery/SmartCMServerList.cs:88`, `:129`, `:205-229`).
Ranking is "least-recently-bad first, then original list order" (`:345-370`); a Bad endpoint is still returned
when every candidate is Bad (`Tests/SmartCMServerListFacts.cs:117-130`), a failure marks every endpoint sharing
the host (`:296-301`), and when the provider is empty and directory fetch is disallowed the list resolves empty
and selection returns null (`:168-174`, `:362-365`).

**Ours.** Candidates come from a bounded, transport-split directory response over an explicit host and path
(`crates/sc-protocol/src/cm_directory.rs:9-11`, `:187-203`), and there is a socket-free deterministic plan that
orders by (excluded, failures, discovery rank, insertion index) and filters by a caller-supplied monotonic time
(`crates/sc-protocol/src/lib.rs:822-871`). Cache freshness is monotonic and policy-driven — a 300 s success TTL
plus exponential retry from 1 s to 60 s after failures (`crates/sc-protocol/src/cm_directory.rs:79-94`,
`:135-184`) — and a physical connect pass walks eligible candidates under a bounded overall deadline, recording
success or failure per candidate (`crates/sc-protocol/src/async_client.rs:949-1063`, policy at `:302-318`). The
host can bypass discovery entirely with its own `(host, port)` list (`docs/adr/0025-session-family-and-bootstrap.md:97-99`);
there is no built-in seed hostname. Crucially, a name that resolves into loopback, a private range, link-local,
unspecified or multicast is **refused rather than connected to**, and the refusal is its own error so it cannot
be confused with a DNS failure (`crates/sc-cdn/src/lib.rs:578`, `:582`; `crates/sc-cdn/src/http.rs:725-741`), and
proxy configuration is never read from the environment (`crates/sc-cdn/src/lib.rs:589-606`). Their side performs
no such address check anywhere: `ServerRecord.CreateServer` accepts any host string as given
(`Steam/Discovery/ServerRecord.cs:53-61`) and the directory endpoint is used verbatim
(`Steam/WebAPI/SteamDirectory.cs:67-95` applies no such check).

**Verdict.** we are ahead.

## 3. Framing, serialization and versioning

**Theirs.** The TCP envelope is a little-endian `u32` length followed by the `VT01` magic, read by allocating
exactly the declared length with no configured cap (`Networking/Steam3/TcpConnection.cs:16`, `:282-313`,
especially `:305`). The EMsg word carries a high protobuf flag tested by mask (`Util/MsgUtil.cs:53-56`), and
three header layouts are parsed by generated structs: basic, extended, and protobuf with an `i32` header length
(`Base/PacketBase.cs:129-142`, `:213-226`, `:297-309`). `CMsgMulti` is recursed with a 4-byte little-endian
length per child and gunzipped when `size_unzipped` is non-zero (`Steam/CMClient.cs:535-569`). There are no
message, header, field, nesting or child-count limits anywhere in that path; the protocol version is a single
pinned constant sent in both `ClientHello` and `ClientLogon` (`Base/Generated/SteamLanguageInternal.cs:605`;
`Steam/CMClient.cs:399-402`).

**Ours.** Same envelope and same protobuf mask, but every step is bounded: envelope prefix plus a per-envelope
payload limit and an incremental decoder that tolerates splits at any byte boundary
(`crates/sc-protocol/src/lib.rs:352-364`, `:1142-1158`, `:1229-1450`). The three header layouts are decoded with
explicit length, version and canary checks (`:2810-2845`), the common protobuf header is encoded field by field
with its routing fields enumerated and the omitted ones documented (`:2103-2161`), and message/body/header/field
counts are all validated (`:2686-2720`, `:2905-2920`). Multi is bounded by child count, per-child size and
nesting depth (`crates/sc-proto/src/lib.rs:124-146`, `:2665-2700`, `:2702-2740` with gzip at `:2713`;
`crates/sc-protocol/src/client.rs:19`), and WebSocket framing has its own frame/message/frames-per-push limits
(`crates/sc-protocol/src/websocket.rs:122-139`). The protocol version is also pinned at 65581, the same value
they use (`crates/sc-content/src/session_bootstrap.rs:25`; `crates/sc-protocol/src/async_client.rs:5519`).

**Verdict.** equivalent.

## 4. Session key handling and crypto defaults

**Theirs.** A fresh 32-byte session key comes from the platform CSPRNG per connection
(`Networking/Steam3/EnvelopeEncryptedConnection.cs:157`) and is RSA-OAEP-SHA1 encrypted together with the
server's challenge using the platform implementation (`:160-169`), with a CRC-32 of the encrypted blob written
into the response (`:171-175`). The channel cipher is AES-256-CBC/PKCS7 with a 16-byte IV whose leading 13 bytes
are truncated HMAC-SHA1 over `random(3) || plaintext` under the first 16 bytes of the session key, and whose
last 3 bytes are the random value; the same construction is recomputed and compared on every inbound message
before the plaintext is released (`Networking/Steam3/NetFilterEncryptionWithHMAC.cs:92-118`, `:120-141`, `:63-70`).
The handshake is a four-state machine that only admits the expected EMsg per state
(`Networking/Steam3/EnvelopeEncryptedConnection.cs:213-231`). Key material is dropped, not overwritten, on
disconnect (`:78-84`).

**Ours.** The same construction, implemented independently: 32 random bytes from `getrandom`
(`crates/sc-protocol/src/steam3.rs:388-390`, `:861-863`), OAEP-SHA1 encryption of key-plus-challenge
(`:729-762`), CRC-32 in the response (`:688-705`), the same 13-plus-3 IV scheme and the same inbound HMAC check
(`:547-590`, `:592-637`), with the comparison done in constant time (`:632`, `:850-859`). We additionally bound
what they do not: challenge length 16..256, handshake body size, envelope size, handshake result, and the
deployment universe must all match before the cipher is installed (`:30-31`, `:39`, `:383-387`, `:396-398`,
`:432-437`, `:663-684`). We already overwrite host-held secrets — refresh tokens, password text, and retained
request payloads are zeroed on drop or removal (`crates/sc-session/src/lib.rs:320-325`, `:365-370`, `:519-529`,
`:717-728`) — but the channel cipher is *not* overwritten: `close` only sets the cipher to `None`
(`crates/sc-protocol/src/steam3.rs:373-378`) and the AES round keys and 16-byte HMAC key are dropped as plain
memory (inference: whether the `aes`/`cipher` crates zeroize on drop for the features we enable, I did not
verify from crate source).

**Verdict.** worth adopting.

**Change shape.** Let the crypto library own OAEP instead of our local MGF1 encoder: the padding is the part of
a hand-rolled RSA path most likely to harbour a silent interop or oracle defect, and the library is
interoperable with the same OAEP-SHA1 construction we already produce (`crates/sc-protocol/src/steam3.rs:764-786`).
Independently of them, make the channel cipher's key material overwrite itself on close and on drop, so the
session key follows the same rule our tokens and payloads already follow.

## 5. Auth and token lifecycle

**Theirs.** An auth session is an object holding the client id, request id, the service's allowed confirmations
sorted into a fixed preference order, and the service's polling interval (`Steam/Authentication/AuthSession.cs:18-55`,
`:240-263`); polling sleeps the service-provided interval and repeats indefinitely until a token appears
(`:181-191`), and a device-confirmation prompt can be abandoned for a code path the host selects (`:75-88`).
Guard-code submission loops until the code is accepted, tolerating `DuplicateRequest` because the mobile approval
may already have won (`Steam/Authentication/CredentialsAuthSession.cs:44-52`). A QR session re-issues the
challenge URL to the caller whenever the service rotates it (`Steam/Authentication/QrAuthSession.cs:26-42`)
and QR auth is a complete flow (`Steam/Authentication/SteamAuthentication.cs:90-118`). Refresh tokens are
exchanged for app access tokens with an optional renewal type (`:63-84`), and the library persists nothing —
tokens are handed back to the caller (`:76-83`).

**Ours.** A refresh token is secret bytes with redacted `Debug`/`Display` and overwrite-on-drop
(`crates/sc-session/src/lib.rs:297-325`); persistence is a host seam with per-account load/save/revoke, and the
only shipped adapter is explicitly in-memory and non-durable (`crates/sc-session/src/credential_store.rs:14-23`,
`:89-112`). The provider retains the token in memory after the credential logon and replays it for
`restore_session` and `reconnect` (`crates/sc-content/src/account_session.rs:707-717`, `:3781-3801`,
`:4055-4064`), and it deliberately asks for a **persistent** session because an ephemeral one yields a token the
standalone access-token logon is refused for with EResult 5 (`:4736-4750`, `:4770-4776`). We poll on the
service's bounded interval up to a fixed attempt ceiling and publish a selectable challenge for each guard kind
(`:620-655`, `:664-700`, `:4511-4543`), which is close to their confirmation-preference model. The one-retry
policy is a classification, not a blind retry: a connection the CM closed, dropped or left silent is the
transport class the host keys its retry on, while a token Steam refused is final
(`crates/sc-session/src/lib.rs:124-142`; `crates/sc-content-ffi/src/session.rs:368-372`, `:1555-1573`), and the
provider itself re-attempts an interrupted token logon against another candidate at most three times
(`crates/sc-content/src/account_session.rs:75`, `:3811-3873`, `:4145-4150`).

**Verdict.** worth adopting.

**Change shape.** Implement the QR auth flow: begin a QR session, publish the challenge URL as an
`AuthenticationChallenge::Qr` the way the other guard kinds are published, and on each poll replace the
advertised URL when the service rotates it (`crates/sc-session/src/lib.rs:409-412` already models the variant
but nothing produces it, and `new_challenge_url` is parsed but unused —
`crates/sc-proto/src/authentication.rs:542`). The schema path for those messages is already inside the locked
closure (`steam/steammessages_auth.steamclient.proto` in `tools/schema/schema-lock.json`), so this is a
generator-unit and provider change, not a provenance change — but verify the generator lock covers the two QR
messages before starting.

## 6. Concurrency model

**Theirs.** They own their loop: a dedicated network thread per connection drives reads and dispatches
(`Networking/Steam3/TcpConnection.cs:129-137`, `:222-280`), an `AsyncJobManager` holds in-flight jobs and a
one-second timer sweeps out jobs past their deadline (`Steam/SteamClient/AsyncJobManager.cs:11-16`, `:122-135`),
and each job has a 10 s timeout that the server can extend by 10 s per job heartbeat
(`Types/JobID.cs:99-106`, `:147-151`). Job life-cycle messages are handled *before* correlation is consulted:
`JobHeartbeat` extends the pending job and `DestJobFailed` fails it by target Job ID
(`Steam/SteamClient/SteamClient.cs:316-321`, `:382-388`), and every pending job is cancelled on disconnect
(`:369`). Callback *dispatch* is still caller-driven — the host calls `RunCallbacks`/`RunWaitCallbacks` — but the
timeout and heartbeat machinery is not (`Steam/SteamClient/CallbackMgr/CallbackMgr.cs:51-115`). Job IDs embed
the process start time and a process-local sequence so two processes cannot collide
(`Steam/SteamClient/SteamClient.cs:275-285`).

**Ours.** Scheduling is host-owned by decision, not omission: the core decides what is due from injected
monotonic time and the host calls `maintain`, `pump` and `reconnect`
(`docs/adr/0025-session-family-and-bootstrap.md:80-81`; `crates/sc-content/src/account_session.rs:3878-3937`,
`:3946`, `:4044-4072`; `docs/adr/0035-host-scheduled-session-maintenance-over-the-abi.md:9-13`). There is no
sweep thread; instead each unified-service call carries its own wall-clock bound
(`crates/sc-protocol/src/client.rs:19-38`, `crates/sc-protocol/src/async_client.rs:1389-1400`) and pending
correlation is bounded and explicitly drained on loss (`crates/sc-transport/src/lib.rs:763-892`;
`crates/sc-protocol/src/async_client.rs:1160-1207`), with replayable versus abandoned requests reported to the
host (`crates/sc-session/src/lib.rs:73-78`, `:729-778`). **A concrete defect this comparison surfaced:** our
router has a special case only for the *connection* heartbeat `CLIENT_HEARTBEAT`
(`crates/sc-protocol/src/router.rs:208-223`), while `JOB_HEARTBEAT = 123` is declared but never handled
(`crates/sc-protocol/src/lib.rs:387-388`) and `DestJobFailed = 113` is absent. Because any message whose target
Job ID matches a pending request is treated as its completion (`crates/sc-protocol/src/router.rs:251-274`), a job
heartbeat would complete an in-flight request with the heartbeat's body and remove the correlation, and the real
response would then fail as `UnknownJob` (`:262-271`) — an inference from the code path, not an observed capture.

**Verdict.** worth adopting.

**Change shape.** Handle the job-life-cycle messages before Job-ID correlation: a job heartbeat should extend
the pending request's deadline and a destination-job failure should fail exactly that request by its target Job
ID, neither of them completing it. This is what their loop buys them that ours currently loses, and it needs no
scheduling change — it is a router branch plus a per-request deadline, so ADR 0025 stays intact.

## 7. Test strategy

**Theirs.** The distinguishing technique is a committed corpus of captured inbound packets, with the direction
and EMsg encoded in the filename, replayed through the real parser and then asserted to post the right callback
type via an internal DEBUG-only injection hook (`SteamKit2/Tests/PacketFacts.cs:23-45`, `:47-79`;
`SteamKit2/Tests/Packets/001_in_8904_k_EMsgClientPICSProductInfoResponse_app480_metadata.bin`;
`Steam/CMClient.cs:435-438`; `SteamKit2/Tests/Helpers/ConnectedSteamClient.cs:7-14`). The byte-level parser gets
its own shape and malformed-input tests (`SteamKit2/Tests/CMClientFacts.cs:14-74`), and server-list behaviour is
pinned including the "all bad but still returned" invariant (`SteamKit2/Tests/SmartCMServerListFacts.cs:117-267`).
A large part of that behavioural set is inside `#if DEBUG`, so it does not run in a release configuration
(`SteamKit2/Tests/CMClientFacts.cs:9`, `SteamKit2/Tests/SmartCMServerListFacts.cs:117`).

**Ours.** There is no committed packet corpus: `test-sources/fixtures/README.md` is a policy placeholder
requiring documented provenance before any fixture lands, so replay is synthetic — a bounded driver that
replays a caller-supplied log and checks the outbound bytes exactly
(`crates/sc-protocol/src/replay.rs:1-11`, `:41-47`). Robustness is covered by hand-written deterministic
pseudo-random sweeps rather than a fuzzer (`crates/sc-proto/src/lib.rs:4540`; `crates/sc-storage/src/lib.rs:1657`;
`crates/sc-content-ffi/src/lib.rs:2442`), and the HTTP path has a loopback fault-injection server
(`test-sources/harness/http-fault/server.js`). There is no `proptest`, `quickcheck`, `arbitrary` or
`cargo-fuzz` dependency anywhere in the workspace (dependency search over `Cargo.toml` files and the crates),
and protocol tests are unconditional rather than release-excluded (`scripts/check-protocol.sh:8-10`).

**Verdict.** worth adopting.

**Change shape.** Build the sanitized inbound corpus they have but we cannot legally take: a committed,
checksummed set of *synthesized* CM messages — one per message family in the locked closure, including a job
heartbeat and a destination-job failure — produced by our own encoders, locked by hash, and replayed through
`decode_message` and the router asserting each one routes or fails the way the family demands. Cheapest
high-value technique available: it is a fixture generator plus a lock file reusing the existing replay driver,
needs no new dependency (which the supply-chain policy would otherwise force through a reviewed exception), and
it would have caught the section 6 router defect.

## Ranked recommendations

| rank | behaviour to adopt | value | risk | rough cost | our file it touches |
|---|---|---|---|---|---|
| 1 | Handle job-life-cycle messages (`JobHeartbeat`, destination-job failure) before Job-ID correlation: extend or fail the pending request, never complete it with the control message | high (silent wrong result plus a lost correlation) | low | S | `crates/sc-protocol/src/router.rs`, `crates/sc-protocol/src/lib.rs`, `crates/sc-protocol/src/async_client.rs` |
| 2 | Sanitized synthesized inbound packet corpus with a hash lock, replayed through decode and route, including the job-life-cycle families | high (our codec is hand-maintained and has no differential oracle) | low | M | `test-sources/fixtures/`, `crates/sc-protocol/src/replay.rs` tests |
| 3 | Let the crypto library own RSA OAEP-SHA1 instead of the local MGF1 encoder | medium-high (hand-written padding is the highest-risk crypto here) | low | S | `crates/sc-protocol/src/steam3.rs` |
| 4 | Overwrite channel key material on close and drop, matching the rule our tokens and payloads already follow | medium (on-disk core dumps and swap) | low | S | `crates/sc-protocol/src/steam3.rs` |
| 5 | Complete the QR auth flow: begin via QR, publish the challenge, rotate the URL when a poll returns a new one | medium (passwordless and headless hosts) | low-medium (generator-lock change and a new live path) | M | `crates/sc-content/src/account_session.rs`, `crates/sc-proto`, `tools/schema/generator-lock.json` |
| 6 | Bound the protocol-class candidate exclusion in time, or add a caller-visible reset, instead of excluding for the process lifetime | medium (availability after one bad handshake) | low | S | `crates/sc-protocol/src/lib.rs` |
| 7 | Carry a per-request progress deadline so a server that keeps reporting progress is not failed by one flat wall-clock bound | medium (long streaming service calls) | low | S/M | `crates/sc-protocol/src/client.rs`, `crates/sc-protocol/src/router.rs` |
| 8 | Mark a failing host bad across its endpoints rather than per `transport://host:port` | low-medium (avoids walking every port of a dead machine) | low | S | `crates/sc-protocol/src/lib.rs` |

## Deliberate differences to keep

- **Caller-driven reconnect with no schedule** (`Steam/CMClient.cs:157-169`) — keep ours. ADR 0025 keeps
  scheduling host-owned (`docs/adr/0025-session-family-and-bootstrap.md:80-81`) and our bounded, jittered policy
  plus transport-versus-credential classification (`crates/sc-session/src/lib.rs:124-142`, `:222-264`) is what
  the host's single retry depends on; adopting their model would delete that signal.
- **Hardcoded fallback CM hostnames** (`Steam/Discovery/SmartCMServerList.cs:58-71`) — keep the host route and
  directory-only discovery. A literal hostname in the SDK ages silently and changes which machine a session
  lands on; ADR 0025 gives the host an explicit candidate list instead
  (`docs/adr/0025-session-family-and-bootstrap.md:97-99`).
- **Wall-clock cache and bad-memory timing** (`Steam/Discovery/SmartCMServerList.cs:88`, `:205-229`) — keep the
  injected monotonic clock (`crates/sc-protocol/src/cm_directory.rs:108-133`,
  `crates/sc-session/src/lib.rs:35-38`); wall-clock arithmetic is neither testable nor safe across a clock step.
- **Unbounded envelope allocation** (`Networking/Steam3/TcpConnection.cs:305`) — keep every size, count and depth
  bound (`crates/sc-protocol/src/lib.rs:1142-1158`, `crates/sc-proto/src/lib.rs:124-146`).
- **Key material dropped without being overwritten** (`Networking/Steam3/EnvelopeEncryptedConnection.cs:78-84`) —
  keep overwrite-on-drop for secrets (`crates/sc-session/src/lib.rs:519-529`) and extend it to the channel key
  (recommendation 4) rather than copying their lifetime handling.
- **Generated-message (de)serialization owned by their .NET types** (`Base/PacketBase.cs:129-142`,
  `Steam/CMClient.cs:493-531`) — keep the independently generated metadata and hand-maintained bounded codec;
  adopting their classes would be both a licence violation and a break of our exact schema-provenance lock
  (`docs/protocol/schema-provenance.md`, `tools/schema/schema-lock.json`).
- **Address policy absent** (`Steam/Discovery/ServerRecord.cs:53-61`) — keep `PublicOnly` refusal for
  name-resolved addresses (`crates/sc-cdn/src/lib.rs:578`, `crates/sc-cdn/src/http.rs:725-741`); a directory
  name that resolves into the local network must not reach it.
- **Behavioural tests that do not run in release** (`SteamKit2/Tests/SmartCMServerListFacts.cs:117`) — keep our
  unconditional checks (`scripts/check-protocol.sh:8-10`).
- **Host-computed machine identity** (`Steam/Handlers/SteamUser/SteamUser.cs:281-282`) — keep the host-supplied
  device identity seed (`crates/sc-content/src/account_session.rs:60`, `:4746-4765`) per ADR 0010/0031; a
  library that derives a hardware fingerprint from the host's environment makes device identity unauditable.
- **Their licence.** LGPL-2.1 (`/tmp/SteamKit/LICENSE:1`) — no code, no translation, no ported method crosses
  into our Apache-2.0-intent tree, at any rank in the table above.

## What I could not establish

- Whether a real CM actually emits `JobHeartbeat` or a destination-job failure for the message families we
  issue. The router defect in section 6 is read from the code path; I did not observe a live trace, and the
  recommendation stands on protocol behaviour rather than on a capture.
- Whether the committed QR generation units already include `CAuthentication_BeginAuthSessionViaQR_*`. The
  schema *path* is locked, but the generation-unit list in `tools/schema/generator-lock.json` is narrower than
  the path, and I did not verify that adding the QR messages needs no generator-lock change.
- Whether our `Aes256` round keys and `hmac_key` are zeroized transitively by the `aes`/`cipher` crates for the
  feature set we enable. I did not read the vendored crate source, so "the channel key is not overwritten" is an
  inference from our own `close` path, not a proof.
- Their test suite was not executed (no .NET toolchain run was attempted), so every test-strategy claim comes
  from reading source; and I did not examine the provenance of the committed `.bin` captures in
  `SteamKit2/Tests/Packets/`.
- Their UDP transport was only skimmed (`Networking/Steam3/UdpConnection.cs:34`, `:418-424`); the retransmission
  and dead-peer constants there are not compared.
- Whether a destination-job failure is the only remaining job-failure EMsg we would need, and whether EMsg 113
  is its locked id (`crates/sc-protocol/src/lib.rs:371-411` declares the progress-heartbeat id but no
  destination-job-failure id at all).
- Their machine-token/`jwt/checkdevice` confirmation path is explicitly unimplemented on their side
  (`Steam/Authentication/AuthSession.cs:158-167`), so there was no counterpart to compare machine auth against.
- Whether any of our `AddressPolicy` refusal paths can be reached by a CM candidate (they are currently enforced
  on the CDN/HTTP connect path, `crates/sc-cdn/src/http.rs:725-741`, not on the CM channel).
