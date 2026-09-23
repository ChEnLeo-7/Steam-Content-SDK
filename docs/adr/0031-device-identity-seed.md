# 0031. Device identity: the host seeds the machine id Steam's logons carry

- Status: Accepted
- Date: 2026-09-23
- Supersedes: nothing
- Related: ADR 0010 (credential and device identity contracts), ADR 0024 (host-facing ABI frame),
  ADR 0025 (session family), ADR 0027 (host-supplied CM proxy), `docs/build-and-device-notes.md`

## Context

ADR 0010 already fixed the ownership: "the host owns secure credential persistence and device identity. The
core receives explicit providers". The core has the derivation -
`SeedDeviceIdentity::machine_id()` turns a host-owned stable seed into the bounded `machine_id` MessageObject
Steam expects - and `AccountSessionConfig.machine_id` feeds both the password path's `device_details` and
every access-token logon.

What was missing was the seam. `engine_options_with_session` hard-coded `machine_id: None`, so no host could
supply one and every logon left without a device identity. The first on-device account restore was refused by
the protocol (`authentication failed during AccessTokenLogon cause=RemoteClosed`), while the platform's own
working client on the same device fills `configuration.machineId` with 64 bytes and sends it on every logon.
`RemoteClosed` carries no `EResult`, so the absence of a device identity is the leading cause rather than a
proven one; what is certain is that the ABI contradicted its own ADR.

## Decision

The engine settings struct gains an appended **device seed** group (`device_seed` bytes +
`device_seed_length`), and the engine derives the `machine_id` from it.

- Appended, like every group before it: a caller whose declared `struct_size` does not cover the pair keeps
  exactly the behaviour it had (no device identity), and a caller that does cover it gets the identity.
- The seed is **host state, not a credential**: it carries no account, token, or key, it is never logged,
  echoed in a status, or included in a diagnostic, and the host persists exactly one per install. A seed that
  changed between logons would look like a new device to Steam Guard, so the platform stores it.
- A seed that cannot form an identity (empty pointer with a non-zero length, or beyond the bounded maximum)
  is reported as an argument error rather than silently logging on without one: an identity-less logon is what
  the remote peer refuses without saying why.
- The CM proxy group's read gate moves from "the current struct size" to its own end constant. Keyed on the
  current size it would have dropped an older caller's proxy the moment this group existed - a latent bug the
  new group exposed.
- ABI minor 15 -> 16, with the layout asserts, the compatibility test that a caller from the CM proxy layout
  still creates an engine, and the refusal tests.

The logon body still omits `machine_name` and `qos_level`, which the platform's working client sends. Those
are protocol fields rather than host inputs; they are left for a later change and recorded here so the gap is
not silently forgotten.

## Consequences

- A host can give the engine a device identity, which is what the session family's logon needs on a platform
  where Steam refuses an identity-less account logon.
- The Kotlin and Node bindings carry the seed in the same change (`SessionOptions.deviceSeed`), so no release
  of this frame has a settings field a binding cannot reach.
- The platform must now own a stable seed. The Android adapter persists 32 random bytes in its files
  directory on first use; a host that loses them will look like a new device, which is the normal consequence
  of losing a device identity.
- Whether the identity alone is enough for the account logon to succeed was an evidence question, and the
  next device reading answered it: it is not. The same restore still reports
  `AccessTokenLogon cause=RemoteClosed` with the identity present, so the field stays (it is what ADR 0010
  requires and what Steam's logons carry) while the remaining candidates - the rest of the logon body and the
  token's own validity for this client - are recorded in `docs/build-and-device-notes.md`.
