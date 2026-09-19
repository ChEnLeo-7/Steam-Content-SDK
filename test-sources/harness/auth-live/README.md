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

Public Workshop metadata mode is credential-free and deliberately separate from account/content mode:

```sh
cargo run --manifest-path test-sources/harness/auth-live/Cargo.toml --offline -- \
  workshop --app 431960 --item 3757825891
```

It performs one bounded HTTPS request and reports only public metadata classification. HTTP `429` is
reported as `rate limited` with `retry=false`; the harness does not retry or treat rate limiting as
evidence that the item is missing, unauthorized, or not Depot-backed. Public HTML also cannot prove
Depot backing or grant download authorization.
