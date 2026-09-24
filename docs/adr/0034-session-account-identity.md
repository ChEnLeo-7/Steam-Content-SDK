# 0034. Session account identity: naming the signed-in account without a token

- Status: Accepted
- Date: 2026-09-24
- Supersedes: nothing
- Related: ADR 0010 (credential and device identity), ADR 0020 (live-development contract), ADR 0024
  (host-facing ABI frame), ADR 0025 (session family), ADR 0029 (Workshop family), ADR 0033 (Workshop
  family completion), `docs/android-workshop-adapter-spec.md`

## Context

Three Workshop calls the product makes are authorized as the signed-in account and take that account as an
input: `PublishedFile.GetUserFiles` for a personal list (`myfiles`, `myfavorites`, `mysubscriptions`,
`myvotes`) and the subscribe/unsubscribe and favourite mutations. The AAR says so at the call: `accountId` is
"the acting account - an identifier the caller already holds, never a credential".

Nothing in the app holds it. `SteamSessionState` carries an account *name* and a persona, not the numeric
id; `AccountWorkshopQuery` carries no account; the credential store holds the refresh token, whose subject
is the account id. The kSteam path never needed the number because its session object owned it. The first
SDK adapter written against the AAR therefore did the only thing available to it: it parsed the stored
refresh token with the old backend's `steamIdFromRefreshToken` helper and used the id inside.

That is wrong twice over. The helper lives in `SteamCredentialStore.kt`, one of the five files the goal
deletes, so the adapter would break the moment the deletion happens. And deriving an identity by decoding a
credential in the product is a boundary the migration is trying to remove: the SDK already parses that token
during restore, and it is the only component that knows the answer with certainty.

## Decision

The session reports the signed-in account's id, and nothing else about it.

- The family gains `sc_session_account_id(session, out_account_id)`, which writes the account's Steam id as
  a `u64` and answers `SC_STATUS_OK` with `0` written when no account is signed in. A zero is "nobody",
  never an account, because Steam ids are never zero.
- The value already exists inside the engine: `sc-content`'s `AccountIdentity` holds the SteamID64 Steam
  reported in the logon response, alongside the profile name, and its own documentation states that neither
  value is a credential
  (`crates/sc-content/src/account_session.rs`, `identity_from_logon`). This change exposes the id through the
  session family; it does not make the engine learn anything new, and it does not read the refresh token.
- The AAR exposes it as `SteamSession.accountId(): Long`, documented as an identifier, not a credential. The
  Node binding follows in the same change (ADR 0024).
- It reports only the account id: no token, no expiry, no persona, no avatar, no account name. The id is an
  identifier the product already shows and stores nothing of; the refresh token stays inside the engine and
  crosses no ABI.
- The app adapter reads the id from the session it already opened and stops importing anything from
  `SteamCredentialStore.kt`, which removes the last adapter dependency on a file the deletion removes.
- This is an additive change: a new function, no new handle, no changed struct, no changed ordinal. It
  takes its own minor move, 16 -> 17: the device-identity change consumed 16, and the Workshop comments
  slice that landed before this one moved no minor at all.

## Consequences

- The three account-scoped Workshop calls have a caller that can address them without decoding a credential,
  and the adapter has no dependency on a file the goal deletes.
- A host can now label the signed-in account with the identifier the Workshop service uses, which is also
  what a personal-list read is authorized as; a mismatch between the two is no longer possible by
  construction.
- The account id is account data. It is not a secret and may be stored, but it is not a log field: the
  redaction rule of ADR 0020 covers it exactly as it covers a persona name, and conformance tests use a
  synthetic id.
- A future need for the account's persona or avatar does not extend this call; that is the player family of
  ADR 0032.
