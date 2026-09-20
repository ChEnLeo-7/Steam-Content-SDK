# Live Authentication Smoke Harness

This harness is opt-in and never runs from the canonical checks. It reads a caller-provided PEM root
bundle, contacts one fixed Steam CM endpoint, and prints only bounded state/result categories. It does
not write tokens, raw responses, credentials, device addresses, or content to disk.

The anonymous mode is the first live slice. It performs two bounded connect/logon/heartbeat/shutdown
passes to exercise reconnect without credentials. It obtains a bounded candidate list from the public
CM directory and tries at most four candidates per pass, excluding a candidate after a protocol-level
failure. Raw TCP is the default and performs the explicit Steam3 channel-encryption handshake because
Steam publishes both TCP and WSS CM candidates; WSS can be selected explicitly. The default root bundle is
`/etc/ssl/certs/ca-certificates.crt`; set `SC_STEAM_ROOTS_PEM` when the host uses another bundle.

The current local evidence includes two successful real TCP passes with anonymous `EResult=1` and
Heartbeat responses. WSS and account/content flows remain separate gates.

Anonymous CM probe:

```sh
cargo run --manifest-path test-sources/harness/auth-live/Cargo.toml --offline -- anonymous
# Optional encrypted WebSocket transport:
cargo run --manifest-path test-sources/harness/auth-live/Cargo.toml --offline -- anonymous \
  --transport wss
```

Account mode accepts the account name as a non-secret argument and reads the password from a local
terminal prompt with echo disabled:

```sh
cargo run --manifest-path test-sources/harness/auth-live/Cargo.toml --offline -- \
  account --account account-name
```

Account mode also accepts `--transport wss`; password input remains local and hidden.

The process may report a typed Guard/device-confirmation/QR challenge. This harness does not bypass or
automatically approve such a challenge. Do not place credentials in shell history, source files,
fixtures, logs, environment snapshots, or CI configuration. Never paste a password, Guard code,
Refresh Token, CDN token, signed URL, or raw response into chat.

Content mode performs one bounded authenticated PICS probe for AppID `431960` and prints only token
grant state, entry counts, and bounded buffer sizes:

```sh
cargo run --manifest-path test-sources/harness/auth-live/Cargo.toml --offline -- \
  content --account account-name
```

Session-liveness mode answers a question the ProductInfo diagnosis cannot: does the connection die on
its own after logon, with no ProductInfo request in flight? It restores the session and then issues one
PICS access-token control request per round (default four rounds, two seconds apart), printing
`SC_SESSION_LIVENESS` per round plus a summary:

```sh
cargo run --manifest-path test-sources/harness/auth-live/Cargo.toml --offline -- \
  session-liveness --account account-name
```

| Observed pattern | Reading |
|---|---|
| Every round succeeds | The session is stable under control traffic; a ProductInfo-specific failure is real |
| A round fails with `connected=false` or a transport cause, and `top_emsgs` shows unrelated traffic | The connection died without ProductInfo involved: the failure is session-level, not ProductInfo-level |
| `logged_off>0` before the failure | Steam ended the session deliberately; read the associated EResult before changing anything |
| `pi_responses>0` | Unexpected here: the probe never requests ProductInfo, so a delivery would itself be a finding |

Both diagnosis modes accept `--transport wss` as well. That is the WSS evidence path: it is currently
expected to stop at `PasswordRsaPublicKey`, and a pass there would close the WSS row.

PICS interoperability diagnosis mode runs four bounded steps on the same authenticated session to
localize a ProductInfo failure without changing any wire semantics: an access-token control request,
PICS product info for the public test App `480`, PICS product info for the target App `431960`, and
the control request again. It prints one redacted `SC_PICS_DIAG` line per step with the outcome, the
typed cause, page/pending state, and cumulative transport counters:

```sh
cargo run --manifest-path test-sources/harness/auth-live/Cargo.toml --offline -- \
  pics-diagnose --account account-name
```

Interpretation, in the order the steps appear. Each step also reports `pi_responses` (ProductInfo
responses the connection delivered), `logged_off` (`ClientLoggedOff` messages delivered), and
`top_emsgs` (the most frequent decoded EMsg values during that step), which separate "Steam refused"
from "Steam answered and this client did not accept the answer":

| Observed pattern | Reading |
|---|---|
| Control before and after both succeed, public App succeeds, target App fails | App-specific visibility or entitlement, not a framing defect |
| A product-info step fails with `pages=0` but `pi_responses>0` | Steam delivered ProductInfo responses that the waiter did not accept: a local routing or page-aggregation defect |
| A product-info step fails with `pages=0`, `pi_responses=0`, `logged_off>0` | Steam kicked the session instead of answering; the request or its account context is refused |
| A product-info step fails with `pi_responses=0`, `logged_off=0`, and `top_emsgs` naming unrelated messages | Steam answered with something else entirely; read `top_emsgs` before changing the request |
| Control before succeeds, everything after fails, control after fails too, later steps showing unchanged counters | The failed request killed the physical connection and the later steps ran on a dead link, so they carry no independent information |
| Every step succeeds | The earlier failure was transient; re-run `content` mode once before changing anything |

The sequence never retries a failed step beyond its own single attempt, never broadens limits, and
never reports a ProductInfo failure as proof of missing entitlement.

The empty-request EMsg probe (`pics-emesg-probe`) is **retired for the ProductInfo question** and kept
only as a bounded instrument: it asked whether EMsg `8903` is served at all, on the theory that an
entry-less request has no body to be wrong. Reading the pinned reference showed the theory is unsound.
`PICSGetProductInfo` always sends at least one App or Package entry and writes a caller-supplied per-entry
access token into it, while this client's diagnostic steps sent `access_token = 0`. An entry-less request
cannot separate "not served" from "nothing to answer", so the probe's negative is withdrawn and the mode
should not be used to conclude anything about ProductInfo. The corrected path is `pics-diagnose`, whose
per-step line now reports `app_entry_carried_access` so a run states which request variant it sent, and `content`,
which sends the token whenever Steam grants a non-zero one.

Manifest mode fetches one Depot's real Manifest over the CDN and reads it end to end: it resolves the
manifest identity, the request code, a CDN token per server and the Depot key, loads an operator-named
trust bundle, fetches through the bounded CDN client, and parses the result with the granted key:

```sh
SC_CA_BUNDLE=/etc/ssl/certs/ca-certificates.crt \
  cargo run --manifest-path test-sources/harness/auth-live/Cargo.toml --offline -- \
  manifest --account account-name
```

`SC_MANIFEST` reports the manifest identity, the received byte count, the SHA-256 of exactly those bytes,
file and chunk counts, how many chunks carry a CRC and how many carry none, the signature length, and
whether the parsed model still holds encrypted names. The CDN URL, the CDN token and the request code are
used inside the SDK and are never printed. A missing or unusable trust bundle is reported as a typed cause
rather than a silent trust-nothing client.

License-package-depot mode resolves the Package half of the content chain: it reads the account's
license list, then asks PICS ProductInfo for a bounded slice of those packages and reads each package
entry's text KeyValues buffer for its `depotids`:

```sh
cargo run --manifest-path test-sources/harness/auth-live/Cargo.toml --offline -- \
  packages --account account-name
```

`SC_PACKAGES_LIVE` reports the license count, the distinct package count, how many packages were
requested and returned, how many carried a readable buffer and its total bytes, how many exposed a
`depotids` section, how many Steam flagged as missing an access value, and the `package:depot` pairs
resolved. Only identities and counts are printed; buffer content never is.

Public Workshop metadata mode is credential-free and deliberately separate from account/content mode:

```sh
cargo run --manifest-path test-sources/harness/auth-live/Cargo.toml --offline -- \
  workshop --app 431960 --item 3757825891
```

It performs one bounded HTTPS request and reports only public metadata classification. HTTP `429` is
reported as `rate limited` with `retry=false`; the harness does not retry or treat rate limiting as
evidence that the item is missing, unauthorized, or not Depot-backed. Public HTML also cannot prove
Depot backing or grant download authorization.
