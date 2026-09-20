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

Empty-request EMsg probe mode answers whether EMsg `8903` is served to this session at all, which the
body-carrying steps above cannot separate from a wrong request body. It sends a control request, then
one PICS ProductInfo request with an empty body, then the control request again:

```sh
cargo run --manifest-path test-sources/harness/auth-live/Cargo.toml --offline -- \
  pics-emesg-probe --account account-name
```

The session pushes unrelated traffic on its own, so the probe does not stop at the first message: it
waits for a completion of its own Job or for a ProductInfo response, and counts every other message.
It keeps waiting past unrelated traffic and stops only on that answer, on the channel read timeout, or
- if unrelated traffic never stops arriving - on a 16-round cap, which is reported as a weaker
negative through `round_cap=true`. `SC_PICS_EMESG` reports `messages` (total), `other` (unrelated),
`correlated` (this request's own completions), `response_emsg` (the answering EMsg), `rounds`,
`round_cap`, `logged_off`, `request_completed`, `pi_responses`, `link_alive_after`, and `unknown`
(the bounded shape fingerprints of unmodelled messages, so an answer under an unexpected EMsg is
visible rather than merely counted as `other`):

| Observed pattern | Reading |
|---|---|
| `correlated>=1` with `response_emsg=8904` | The EMsg is served and an empty body is answered: a body-carrying failure is a request-body or field-semantics defect |
| `correlated=0`, `cause=ReadTimeout`, `round_cap=false`, `other>0` | The EMsg is not answered for this session; the `other` messages were unrelated push traffic and Steam then went silent. This is the observed case recorded in ADR 0021, so the path is frozen pending a schema-closure decision rather than further probing |
| `correlated=0`, `cause=ReadTimeout`, `round_cap=false`, `other=0` | Steam stayed silent for the whole bounded wait |
| `correlated=0`, `round_cap=true` | Unrelated traffic was still arriving when the round cap was reached: a weaker negative, not proof of silence; re-run rather than concluding |
| `unknown=[...]` naming a new EMsg with response-shaped fields | Steam may have answered under an unmodelled EMsg: compare the field numbers against the locked `CMsgClientPICSProductInfoResponse` metadata before concluding anything |
| `logged_off>0` | Steam ended the session during the probe, which itself explains the silence; read the EResult before changing the request |
| `cause` is a transport or `Disconnected` cause | The link failed during the probe; the `control_after` line states whether it survived |
| `control_before` or `control_after` not `ok` | The session was already unhealthy, so the empty-request line carries no independent information |

The probe sends exactly one request per run, never retries, and never treats a timeout as proof that
the account lacks entitlement.

Public Workshop metadata mode is credential-free and deliberately separate from account/content mode:

```sh
cargo run --manifest-path test-sources/harness/auth-live/Cargo.toml --offline -- \
  workshop --app 431960 --item 3757825891
```

It performs one bounded HTTPS request and reports only public metadata classification. HTTP `429` is
reported as `rate limited` with `retry=false`; the harness does not retry or treat rate limiting as
evidence that the item is missing, unauthorized, or not Depot-backed. Public HTML also cannot prove
Depot backing or grant download authorization.
