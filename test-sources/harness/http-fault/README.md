# Local HTTP Fault Harness

This dependency-free Node.js harness provides deterministic loopback-only responses for transport,
retry, timeout, and partial-body tests. It does not contact Steam or any external service.

## Run The End-To-End Check

From the SDK repository root:

```sh
./scripts/check-http-fault.sh
```

The check first runs the dependency-free Node self-test. It then starts the server on `127.0.0.1`
with an ephemeral operating-system-assigned port and runs the standalone Rust client. The client
adapts `std::net::TcpStream` to `sc_cdn::HttpClient`, validates response framing through
`sc-transport`, and exercises chunking, status failover, and phase-specific deadlines. The script
applies outer process timeouts and always terminates the server.

The Rust source is an isolated Cargo workspace under `rust-client/`, with its own lockfile and path
dependencies on `sc-cdn` and `sc-transport`. Cargo output is redirected to the SDK's
`target/http-fault/`. Temporary server coordination files are created only under `/tmp` and removed
on exit.

## Run Manually

```sh
node test-sources/harness/http-fault/server.js
```

The first output line is the loopback origin, for example `http://127.0.0.1:43127`. Pass an optional
port as the sole argument to use a fixed port. The server rejects non-loopback bind addresses in its
module API and shuts down on `SIGINT` or `SIGTERM`.

## Routes

| Route | Deterministic behavior |
|---|---|
| `/success` | Immediate `200` response with a correct content length. |
| `/delayed-headers` | Waits 80 ms before sending headers and body. |
| `/delayed-first-byte` | Flushes headers, then waits 80 ms before sending the body. |
| `/body-stall` | Sends one body segment, stalls for 80 ms, then sends the remainder. |
| `/truncation` | Declares the full fixture length, sends a prefix, then resets the socket. |
| `/wrong-content-length` | Sends a complete fixture and cleanly ends with a declared length seven bytes too large. |
| `/status?code=418` | Returns the requested status from 400 through 599 with a deterministic body. |
| `/chunked` | Sends three fixed chunks in order, 20 ms apart, using chunked transfer encoding. |

`server.js` exports `createFaultServer`, body fixtures, and default timing values for standalone
clients that need to start the harness in-process or override delays.

## Isolation

The harness uses only Node.js standard-library modules, accepts no credentials, and binds only to
`127.0.0.1`. The Rust client accepts only an exact `http://127.0.0.1:<non-zero-port>` origin from
its first argument or `SC_HTTP_FAULT_ORIGIN`. Its request adapter permits only fixed synthetic
`.test` hosts and always connects directly to the validated loopback origin, so it cannot resolve or
contact Steam or another external host. The harness does not read or write sibling WallHub projects.
