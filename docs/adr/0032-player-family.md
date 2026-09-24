# 0032. Player family: the two readings the Workshop family cannot answer

- Status: Accepted
- Date: 2026-09-24
- Supersedes: nothing
- Related: ADR 0020 (live-development contract), ADR 0024 (host-facing ABI frame), ADR 0029 (Workshop
  family), ADR 0030 (manifest file listing), `docs/android-workshop-adapter-spec.md`

## Context

The Android deletion checklist mapped every method the product calls on its Steam-facing repositories
onto an SDK capability, and four of them have no SDK entry point at all. Two of those four are not
Workshop facts:

- `SteamPlaytimeRepository.getAppPlaytime(appId)` reads the signed-in account's own playtime. kSteam
  serves it through `player.GetOwnedGames`, filtering to one `appid` and consuming `playtime_forever`,
  `playtime_2weeks`, and `rtime_last_played` (`KSteamSessionRepository.kt:1879`).
- `AccountWorkshopRepository.resolveAuthorDisplayName(workshopId)` reads an item's `creator` account id
  from the Workshop details response and turns it into a display name through
  `player.GetPlayerLinkDetails`, consuming `public_data.persona_name` and `sha_digest_avatar`
  (`KSteamSessionRepository.kt:1752,1186`).

The Workshop family cannot answer either one. Its author field is an account identifier
(`WorkshopItemField.AUTHOR`, `crates/sc-content-ffi/src/workshop.rs`), the only text ordinals in the
details result are title, description, and preview URL, and the core item model carries no persona or
playtime field (`crates/sc-workshop/src/model.rs`). The AAR exposes no player call of any kind.

ADR 0020 keeps Steam protocol out of both platforms: "Neither platform may own a second Steam protocol,
authorization, Manifest, CDN, download-recovery, or Range-cache backend after migration." So these two
readings cannot stay in the app the way MPKG/ETC2 conversion does; they need an SDK family, or the
product drops the reading. The capability list in ADR 0020 does not name them, which makes that a
capability decision, but it does not make a second protocol implementation permissible.

That decision was taken when the final objective became complete replacement of the old backend: the
2026-09-22 revision of `docs/schema-review-request-workshop.md` supersedes its own earlier "deferred" and
locks `steam/steammessages_player.steamclient.proto`, naming exactly these two surfaces and these two call
sites as the demand. So this ADR fixes the family's shape rather than reopening whether the readings
belong to the SDK at all.

## Decision

The SDK exposes a **player family** with exactly the two readings the product needs, and nothing more.

- Steam side: `Player.GetPlayerLinkDetails#1` for persona name and avatar hash, and
  `Player.GetOwnedGames#1` for playtime, both through the same authenticated unified-message path the
  Workshop family already uses (`crates/sc-protocol/src/async_client.rs`). `GetOwnedGames` is requested
  with the signed-in account's own steam id, `include_played_free_games`, and an `appids_filter` of the
  one app asked for, matching the old behaviour.
- Host-facing surface: `sc_player_profiles_open` / `sc_player_profiles_count` /
  `sc_player_profile_field_read` / `sc_player_profile_text_copy` / `sc_player_profiles_release` for a
  bounded set of account ids, and `sc_player_playtime_read` for one app id. Profiles are a child handle
  of the engine that produced them, retired with it like every other child handle; the playtime call
  answers with one versioned caller-owned row.
- The playtime row carries `present` separately from the counters, because "this account has no record
  for this app" is a different answer from "the account played it for zero minutes", and the ABI's
  status set has no not-found value.
- The row and the text copies expose the avatar **hash**, never a URL: constructing an avatar URL stays
  a product rule, exactly as it is on the old path.
- The family is one capability bit (`capability::PLAYER`, the next free bit after the Workshop family),
  set only when the session-backed player plane is installed, so a host that finds it clear reports
  unsupported instead of reading an empty persona. The ABI minor moves 16 -> 17 (ADR 0024) and the
  Kotlin and Node bindings follow in the same change.
- Live readings stay redacted under ADR 0020: a persona name, an avatar hash, or a playtime figure from
  a real account is never printed into a log, a fixture, or a report.

## Consequences

- Persona and playtime stop being a reason to keep kSteam, and the app-side adapter can fill the author
  and playtime fields it currently leaves empty.
- The ABI grows one capability bit (`capability::PLAYER`, bit 7, the first free bit after the Workshop
  family's bit 6) and a handle kind (`5` in `sc_handle_release`, after engine, task, stream, and manifest
  files). Both are additive: no existing signature, ordinal, or struct changes, so the session, content,
  download, and range evidence already gathered stays valid. The minor moves 18 -> 19, after the session account identity of ADR 0034 takes 16 -> 17 and the Workshop
  completion change of ADR 0033 takes 17 -> 18; families that land in the same release are advertised from
  the release that carries the highest minor they need.
- Two more Steam methods need hand-written proto messages and the same per-call guard, error mapping,
  and test treatment the Workshop methods have, including a synthetic provider test that never contacts
  Steam.
- Persona is account data, so this family is one more place where a redaction mistake could leak a real
  account's display name. The conformance tests assert on shapes and on a synthetic name only.
- The family is deliberately narrow. A future product need for friends, avatars at other sizes, or
  achievement data is a new decision, not an extension of this one.
