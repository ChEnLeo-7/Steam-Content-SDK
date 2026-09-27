# 0036. The logon challenge names every confirmation it allows, and the host may select one

- Status: Accepted
- Date: 2026-09-27
- Supersedes: nothing
- Related: ADR 0024 (host-facing ABI frame), ADR 0025 (session family), ADR 0035 (host-scheduled session
  maintenance)

## Context

Steam's credential logon answers `CAuthentication_BeginAuthSessionViaCredentials_Response` with
`allowed_confirmations`, a list of the ways this account may confirm the sign-in. Three of them are real
flows this build can serve:

- `EmailCode` (2) - a code Steam emails to the account's address;
- `DeviceCode` (3) - a code from the account's Steam Guard mobile authenticator;
- `DeviceConfirmation` (4) - an approval tapped in the Steam mobile app.

The account chooses which of them it allows; the client does not. `EmailConfirmation` (5) and `MachineToken`
(6) are service types this build cannot answer, and `None` (1) needs no challenge at all.

The provider took the **first entry it could map**, in Steam's own order:

```rust
let challenge = begin.allowed_confirmations.iter().find_map(challenge_for_confirmation);
```

That order is not a contract. The pinned schema carries the field as a plain
`repeated .CAuthentication_AllowedConfirmation` with no ordering note, and an account can allow several at
once. So an account whose owner had configured the mobile-app approval was asked to type a code whenever an
emailed or authenticator code happened to be listed first - which is what a live report described.

The old surface also left the host no say: the challenge event names one kind, and nothing could ask for
another. So even a host that knew the account allowed both could not offer the account holder the choice.

## Decision

Report the whole set, prefer the approval, and let the host select.

- `sc-session` gains `SteamGuardChoice` (`EmailCode`, `DeviceCode`, `DeviceConfirmation`) with `ALL` in the
  order a host should offer them and `is_code` for the two that need a code read out.
- `AccountSessionProvider` records every allowed choice on its pending authentication, and selects with a new
  `preferred_confirmation`: **`DeviceConfirmation` when the account allows it, otherwise the service's own
  order**. A type it cannot answer is still skipped, so an account that allows only `EmailConfirmation` or
  `MachineToken` keeps the poll fallback it had.
- `SessionProvider` gains `guard_choices` and `choose_guard`, the latter defaulting to an unsupported
  operation so a provider with no challenge - or one that predates this - is unaffected. `Session` exposes
  both.
- `choose_guard` accepts only a choice the service offered, records it as the confirmation a submitted code
  will be validated as, and publishes the challenge again so a host re-renders from what it asked for.
- A poll that began on a device confirmation yields as soon as the selection changes; a poll that began after
  a code was submitted runs to its end. That is what lets an account holder switch from "approve on my phone"
  to "I will type a code" while the approval is still pending.
- ABI minor 28 -> 29, two new symbols and no changed struct or ordinal:
  `sc_session_guard_choices(session, out_mask)` reports a bitmask of the choice bits, and
  `sc_session_choose_guard(session, choice)` takes one of the ordinals. The Kotlin binding and the JNI bridge
  carry both.

## Consequences

- An account that allows a mobile-app approval is no longer told to type a code by default, which is the
  defect this record fixes.
- An account holder who prefers a code - a shared device, an authenticator they can read, an email they
  would rather use - can still select that, and the choice is the service's own answer rather than a client
  guess.
- The three flows stay distinguishable end to end: the ABI names them separately, the provider validates a
  code against the selection, and nothing collapses them into one "code" concept.
- Device verification is owed. The offline tests pin the preference, the offered set, the skipped types, and
  `is_code`; whether the service's list for a given account contains what this record assumes is a reading
  the next device session must take.
