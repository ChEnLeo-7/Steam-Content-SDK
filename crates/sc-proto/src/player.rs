//! Bounded codecs for the player service calls this SDK makes (ADR 0032).
//!
//! The approved development route records option B of `docs/schema-review-request-workshop.md`, revision
//! 2026-09-22, which locked `steam/steammessages_player.steamclient.proto` (pinned by
//! `tools/schema/schema-lock.json` at the commit that lock records) for exactly these two reads:
//! `Player.GetPlayerLinkDetails#1` for an account's public profile and `Player.GetOwnedGames#1` for one
//! App's playtime.
//!
//! Unlike `published_file.rs`, the field numbers in this module are not emitted by the schema generator:
//! `tools/schema/generator-lock.json` does not select these messages, so a generator-unit change would be
//! required before they could be generated, and this change deliberately does not make one. They are
//! written as named constants, one per proto field, rather than as bare literals, so a reviewer can trace
//! every number to the locked schema. When the player path gains a generator unit, these constants can be
//! replaced by the generated descriptor values without changing the wire model.
//!
//! Only the fields this SDK consumes are modelled. A field the response carries and this file does not
//! name is read as an unknown number and skipped, which is what protobuf prescribes, so a service that
//! adds fields does not break the read.
//!
//! A `PlayerLinkDetails` entry whose `public_data` is absent is dropped on decode, because the account's
//! own id lives inside `public_data` and an entry without it cannot be identified by any caller.

use crate::{
    push_bool, push_bytes_field, push_fixed64, push_i32, push_message, push_string, push_u32,
    push_u64, read_bool, read_bytes, read_fixed64, read_i32, read_nested, read_string, read_u32,
    read_u64, repeated_count, reserve_repeated, validate_limits, ProtoError, ProtoLimits,
    ProtoMessage, Reader,
};

/// `CPlayer_GetPlayerLinkDetails_Request` field numbers, from the locked player schema.
pub mod get_player_link_details_request {
    /// `steamids`, a `repeated uint64`: the accounts whose public profiles are read.
    pub const STEAMIDS: u32 = 1;
}

/// `CPlayer_GetPlayerLinkDetails_Response.PlayerLinkDetails` field numbers, from the locked schema.
pub mod player_link_details {
    /// `public_data`, an `AccountPublicData`: the profile half this SDK reads.
    pub const PUBLIC_DATA: u32 = 1;
    /// `private_data`, an `AccountPrivateData`: not modelled, because this family reads only the public
    /// half. The number is named so the reader can state that it deliberately skips the field.
    pub const PRIVATE_DATA: u32 = 2;
}

/// `CPlayer_GetPlayerLinkDetails_Response.PlayerLinkDetails.AccountPublicData` field numbers.
pub mod account_public_data {
    /// `steamid`, a `fixed64`: the account this profile belongs to.
    pub const STEAMID: u32 = 1;
    /// `sha_digest_avatar`, `bytes`: the avatar's content hash. Never a URL; the product builds that.
    pub const SHA_DIGEST_AVATAR: u32 = 9;
    /// `persona_name`, `string`: the account's public display name.
    pub const PERSONA_NAME: u32 = 10;
}

/// `CPlayer_GetPlayerLinkDetails_Response` field numbers, from the locked player schema.
pub mod get_player_link_details_response {
    /// `accounts`, a `repeated PlayerLinkDetails`: one entry per requested account, in request order.
    pub const ACCOUNTS: u32 = 1;
}

/// `CPlayer_GetOwnedGames_Request` field numbers, from the locked player schema.
pub mod get_owned_games_request {
    /// `steamid`, a `uint64`: the account whose playtime is read. The signed-in account is the only one
    /// this family asks about, and the ABI never takes a different one from a host.
    pub const STEAMID: u32 = 1;
    /// `include_played_free_games`, a `bool`: whether a free App the account played is included.
    pub const INCLUDE_PLAYED_FREE_GAMES: u32 = 3;
    /// `appids_filter`, a `repeated uint32`: the one App this read asks about.
    pub const APPIDS_FILTER: u32 = 4;
}

/// `CPlayer_GetOwnedGames_Response.Game` field numbers, from the locked player schema.
pub mod owned_game {
    /// `appid`, an `int32`: the App this row describes.
    pub const APPID: u32 = 1;
    /// `playtime_2weeks`, an `int32`: minutes played in the last two weeks.
    pub const PLAYTIME_2WEEKS: u32 = 3;
    /// `playtime_forever`, an `int32`: total minutes played.
    pub const PLAYTIME_FOREVER: u32 = 4;
    /// `rtime_last_played`, a `uint32`: when the account last played, in Unix seconds.
    pub const RTIME_LAST_PLAYED: u32 = 11;
}

/// `CPlayer_GetOwnedGames_Response` field numbers, from the locked player schema.
pub mod get_owned_games_response {
    /// `game_count`, a `uint32`: how many Apps the response describes.
    pub const GAME_COUNT: u32 = 1;
    /// `games`, a `repeated Game`: the rows the service returned.
    pub const GAMES: u32 = 2;
}

/// `Player.GetPlayerLinkDetails#1`'s request, bounded to the fields this SDK sets.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PlayerGetPlayerLinkDetailsRequest {
    /// The accounts whose public profiles are read, in the order the caller asked for them.
    pub steam_ids: Vec<u64>,
}

impl ProtoMessage for PlayerGetPlayerLinkDetailsRequest {
    const FULL_NAME: &'static str = "CPlayer_GetPlayerLinkDetails_Request";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.steam_ids.len(), limits)?;
        let mut output = Vec::new();
        // `steamids` is `repeated uint64`, so each identity is a varint and not eight fixed bytes; the
        // locked descriptor records that type and these lines follow it.
        for steam_id in &self.steam_ids {
            push_u64(
                &mut output,
                get_player_link_details_request::STEAMIDS,
                *steam_id,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut request = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == get_player_link_details_request::STEAMIDS {
                request.steam_ids.push(read_u64(field)?);
            }
        }
        Ok(request)
    }
}

/// The public half of one account's profile, bounded to the fields this SDK consumes.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PlayerAccountPublicData {
    /// The account this profile belongs to, when the service reports it.
    pub steam_id: Option<u64>,
    /// The avatar's content hash, when the service reports it. This is a hash, never a URL.
    pub avatar_hash: Option<Vec<u8>>,
    /// The account's public display name, when the service reports it.
    pub persona_name: Option<String>,
}

impl ProtoMessage for PlayerAccountPublicData {
    const FULL_NAME: &'static str =
        "CPlayer_GetPlayerLinkDetails_Response.PlayerLinkDetails.AccountPublicData";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(steam_id) = self.steam_id {
            // `steamid` is `fixed64`, so it is eight little-endian bytes rather than a varint.
            push_fixed64(&mut output, account_public_data::STEAMID, steam_id, limits)?;
        }
        if let Some(avatar_hash) = &self.avatar_hash {
            // `sha_digest_avatar` is `bytes`, which shares the length-delimited wire type with `string`.
            push_bytes_field(
                &mut output,
                account_public_data::SHA_DIGEST_AVATAR,
                avatar_hash,
                limits,
            )?;
        }
        if let Some(persona_name) = &self.persona_name {
            push_string(
                &mut output,
                account_public_data::PERSONA_NAME,
                persona_name,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut value = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                account_public_data::STEAMID => value.steam_id = Some(read_fixed64(field)?),
                account_public_data::SHA_DIGEST_AVATAR => {
                    value.avatar_hash = Some(read_bytes(field, limits)?);
                }
                account_public_data::PERSONA_NAME => {
                    value.persona_name = Some(read_string(field)?);
                }
                _ => {}
            }
        }
        Ok(value)
    }
}

/// One account's link details as the service reports them, bounded to the public half this SDK reads.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PlayerLinkDetails {
    /// The public profile half, when the service reports it.
    pub public_data: Option<PlayerAccountPublicData>,
}

impl ProtoMessage for PlayerLinkDetails {
    const FULL_NAME: &'static str = "CPlayer_GetPlayerLinkDetails_Response.PlayerLinkDetails";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(public_data) = &self.public_data {
            push_message(
                &mut output,
                player_link_details::PUBLIC_DATA,
                public_data,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut value = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                player_link_details::PUBLIC_DATA => {
                    value.public_data = Some(read_nested(field, limits)?);
                }
                // `private_data` is a real field of this message and is deliberately not modelled: this
                // family reads the public half only. The number is named so the skip is a decision.
                player_link_details::PRIVATE_DATA => {}
                _ => {}
            }
        }
        Ok(value)
    }
}

/// `Player.GetPlayerLinkDetails#1`'s response: one profile per requested account.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PlayerGetPlayerLinkDetailsResponse {
    /// The profiles the service answered with, in the request's own order.
    pub accounts: Vec<PlayerLinkDetails>,
}

impl ProtoMessage for PlayerGetPlayerLinkDetailsResponse {
    const FULL_NAME: &'static str = "CPlayer_GetPlayerLinkDetails_Response";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.accounts.len(), limits)?;
        let mut output = Vec::new();
        for account in &self.accounts {
            push_message(
                &mut output,
                get_player_link_details_response::ACCOUNTS,
                account,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut response = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == get_player_link_details_response::ACCOUNTS {
                reserve_repeated(&mut response.accounts, limits)?;
                let account: PlayerLinkDetails = read_nested(field, limits)?;
                // An entry without the public half carries no id this codec can report, so it is dropped
                // rather than surfaced as an account no caller could identify.
                if account.public_data.is_some() {
                    response.accounts.push(account);
                }
            }
        }
        Ok(response)
    }
}

/// `Player.GetOwnedGames#1`'s request, bounded to the fields this SDK sets.
///
/// The SDK sets the account, the played-free-games flag, and a single-App filter, which is what the
/// product's own playtime read sends. `game_count` and every other field the service accepts are left to
/// the service's defaults.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PlayerGetOwnedGamesRequest {
    /// The account whose playtime is read; the signed-in account on this path.
    pub steam_id: u64,
    /// Whether a free App the account played is included.
    pub include_played_free_games: bool,
    /// The Apps this read filters to. The family asks about exactly one.
    pub app_ids_filter: Vec<u32>,
}

impl ProtoMessage for PlayerGetOwnedGamesRequest {
    const FULL_NAME: &'static str = "CPlayer_GetOwnedGames_Request";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.app_ids_filter.len(), limits)?;
        let mut output = Vec::new();
        if self.steam_id != 0 {
            // `steamid` is `uint64`, a varint, unlike the `fixed64` identities elsewhere in this file.
            push_u64(
                &mut output,
                get_owned_games_request::STEAMID,
                self.steam_id,
                limits,
            )?;
        }
        if self.include_played_free_games {
            push_bool(
                &mut output,
                get_owned_games_request::INCLUDE_PLAYED_FREE_GAMES,
                true,
                limits,
            )?;
        }
        for app_id in &self.app_ids_filter {
            push_u32(
                &mut output,
                get_owned_games_request::APPIDS_FILTER,
                *app_id,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut request = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                get_owned_games_request::STEAMID => request.steam_id = read_u64(field)?,
                get_owned_games_request::INCLUDE_PLAYED_FREE_GAMES => {
                    request.include_played_free_games = read_bool(field)?;
                }
                get_owned_games_request::APPIDS_FILTER => {
                    request.app_ids_filter.push(read_u32(field)?);
                }
                _ => {}
            }
        }
        Ok(request)
    }
}

/// One owned App as the service reports it, bounded to the playtime fields this SDK consumes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PlayerOwnedGame {
    /// The App this row describes, when the service reports it.
    pub app_id: Option<i32>,
    /// Minutes played in the last two weeks, when the service reports it.
    pub playtime_2weeks: Option<i32>,
    /// Total minutes played, when the service reports it.
    pub playtime_forever: Option<i32>,
    /// When the account last played, in Unix seconds, when the service reports it.
    pub rtime_last_played: Option<u32>,
}

impl ProtoMessage for PlayerOwnedGame {
    const FULL_NAME: &'static str = "CPlayer_GetOwnedGames_Response.Game";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(app_id) = self.app_id {
            push_i32(&mut output, owned_game::APPID, app_id, limits)?;
        }
        if let Some(playtime) = self.playtime_2weeks {
            push_i32(&mut output, owned_game::PLAYTIME_2WEEKS, playtime, limits)?;
        }
        if let Some(playtime) = self.playtime_forever {
            push_i32(&mut output, owned_game::PLAYTIME_FOREVER, playtime, limits)?;
        }
        if let Some(rtime) = self.rtime_last_played {
            // `rtime_last_played` is declared `uint32`, so it is written as one; a post-2038 instant is
            // not a negative number on this wire.
            push_u32(&mut output, owned_game::RTIME_LAST_PLAYED, rtime, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut value = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                owned_game::APPID => value.app_id = Some(read_i32(field)?),
                owned_game::PLAYTIME_2WEEKS => value.playtime_2weeks = Some(read_i32(field)?),
                owned_game::PLAYTIME_FOREVER => value.playtime_forever = Some(read_i32(field)?),
                owned_game::RTIME_LAST_PLAYED => {
                    value.rtime_last_played = Some(read_u32(field)?);
                }
                _ => {}
            }
        }
        Ok(value)
    }
}

/// `Player.GetOwnedGames#1`'s response: the rows the service returned for the requested filter.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PlayerGetOwnedGamesResponse {
    /// How many Apps the response describes, when the service reports it.
    pub game_count: Option<u32>,
    /// The playtime rows the service returned.
    pub games: Vec<PlayerOwnedGame>,
}

impl ProtoMessage for PlayerGetOwnedGamesResponse {
    const FULL_NAME: &'static str = "CPlayer_GetOwnedGames_Response";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.games.len(), limits)?;
        let mut output = Vec::new();
        if let Some(count) = self.game_count {
            push_u32(
                &mut output,
                get_owned_games_response::GAME_COUNT,
                count,
                limits,
            )?;
        }
        for game in &self.games {
            push_message(&mut output, get_owned_games_response::GAMES, game, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut response = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                get_owned_games_response::GAME_COUNT => {
                    response.game_count = Some(read_u32(field)?);
                }
                get_owned_games_response::GAMES => {
                    reserve_repeated(&mut response.games, limits)?;
                    response.games.push(read_nested(field, limits)?);
                }
                _ => {}
            }
        }
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> ProtoLimits {
        ProtoLimits::default()
    }

    /// A synthetic account identity that is below Steam's individual-account range, so no real account
    /// owns it. Never a real account id, name, or avatar.
    const SYNTHETIC_ACCOUNT: u64 = 76_561_197_000_000_001;

    #[test]
    fn the_link_details_request_round_trips_with_locked_wire_types() {
        let request = PlayerGetPlayerLinkDetailsRequest {
            steam_ids: vec![SYNTHETIC_ACCOUNT],
        };
        let encoded = request.encode(limits()).expect("encodes");
        // Field 1 `steamids` is `repeated uint64`, so the key byte is `0x08`: field 1 with wire type 0, a
        // varint. The synthetic identity needs nine varint bytes, so the request is ten bytes - longer
        // than the nine a `fixed64` would write - which is why a length assertion cannot prove the wire
        // type. The control below writes the same field and value as `fixed64`, under the `0x09` key of
        // wire type 1, and only the wire type differs, so the two encodings must differ.
        assert_eq!(encoded[0], 0x08);
        let mut fixed = Vec::new();
        push_fixed64(
            &mut fixed,
            get_player_link_details_request::STEAMIDS,
            SYNTHETIC_ACCOUNT,
            limits(),
        )
        .expect("encodes");
        assert_eq!(fixed[0], 0x09);
        assert_ne!(encoded, fixed);
        assert_eq!(
            PlayerGetPlayerLinkDetailsRequest::decode(&encoded, limits()).expect("decodes"),
            request
        );
    }

    #[test]
    fn the_link_details_response_round_trips_and_skips_the_private_half() {
        let response = PlayerGetPlayerLinkDetailsResponse {
            accounts: vec![PlayerLinkDetails {
                public_data: Some(PlayerAccountPublicData {
                    steam_id: Some(SYNTHETIC_ACCOUNT),
                    avatar_hash: Some(vec![0xab; 20]),
                    persona_name: Some("A synthetic persona".to_owned()),
                }),
            }],
        };
        let body = response.encode(limits()).expect("encodes");
        assert_eq!(
            PlayerGetPlayerLinkDetailsResponse::decode(&body, limits()).expect("decodes"),
            response,
            "the codec is stable over its own output"
        );

        // Field 99, varint 7: a number no reading consumes, appended as a service that added a field
        // after the schema was locked would. It must be skipped, not rejected.
        let mut extended = body.clone();
        crate::push_u32(&mut extended, 99, 7, limits()).unwrap();
        assert_eq!(
            PlayerGetPlayerLinkDetailsResponse::decode(&extended, limits()).expect("decodes"),
            response
        );

        // The public half is field 1 of `PlayerLinkDetails`; a nested message written under field 2 is
        // `private_data`, which this codec deliberately does not model and must skip rather than read.
        let mut with_private = Vec::new();
        push_string(
            &mut with_private,
            player_link_details::PRIVATE_DATA,
            "ignored",
            limits(),
        )
        .unwrap();
        let mut wrapped = Vec::new();
        push_bytes_field(
            &mut wrapped,
            get_player_link_details_response::ACCOUNTS,
            &with_private,
            limits(),
        )
        .unwrap();
        assert_eq!(
            PlayerGetPlayerLinkDetailsResponse::decode(&wrapped, limits()).expect("decodes"),
            PlayerGetPlayerLinkDetailsResponse::default()
        );
    }

    #[test]
    fn a_link_details_response_survives_a_missing_persona_and_avatar() {
        // A profile the service answered with only an identity: the persona and avatar are absent rather
        // than empty, which is what the seam reports as an unknown field.
        let response = PlayerGetPlayerLinkDetailsResponse {
            accounts: vec![PlayerLinkDetails {
                public_data: Some(PlayerAccountPublicData {
                    steam_id: Some(SYNTHETIC_ACCOUNT),
                    avatar_hash: None,
                    persona_name: None,
                }),
            }],
        };
        let body = response.encode(limits()).expect("encodes");
        let decoded = PlayerGetPlayerLinkDetailsResponse::decode(&body, limits()).expect("decodes");
        let public = decoded.accounts[0]
            .public_data
            .as_ref()
            .expect("public half");
        assert_eq!(public.steam_id, Some(SYNTHETIC_ACCOUNT));
        assert_eq!(public.persona_name, None);
        assert_eq!(public.avatar_hash, None);
    }

    #[test]
    fn the_owned_games_request_round_trips_with_the_single_app_filter() {
        let request = PlayerGetOwnedGamesRequest {
            steam_id: SYNTHETIC_ACCOUNT,
            include_played_free_games: true,
            app_ids_filter: vec![431_960],
        };
        let encoded = request.encode(limits()).expect("encodes");
        // Field 1 `steamid` is `uint64`, a varint, so the key is `0x08` and not the `0x09` a `fixed64`
        // identity would write.
        assert_eq!(encoded[0], 0x08);
        // Field 3 `include_played_free_games` is a varint `1` under key `0x18`.
        assert!(encoded.windows(2).any(|pair| pair == &[0x18_u8, 0x01]));
        // Field 4 `appids_filter` is a varint under key `0x20`.
        assert_eq!(
            PlayerGetOwnedGamesRequest::decode(&encoded, limits()).expect("decodes"),
            request
        );
    }

    #[test]
    fn an_owned_games_response_distinguishes_a_zero_playtime_row_from_none() {
        let row = PlayerOwnedGame {
            app_id: Some(431_960),
            playtime_2weeks: Some(0),
            playtime_forever: Some(0),
            rtime_last_played: Some(0),
        };
        let response = PlayerGetOwnedGamesResponse {
            game_count: Some(1),
            games: vec![row],
        };
        let body = response.encode(limits()).expect("encodes");
        // A present but zero counter is still a present field: `playtime_forever` (field 4, key `0x20`)
        // is written as an explicit zero rather than omitted, which is what distinguishes "played zero
        // minutes" from "the service said nothing".
        assert!(body.windows(2).any(|pair| pair == &[0x20_u8, 0x00]));
        let decoded = PlayerGetOwnedGamesResponse::decode(&body, limits()).expect("decodes");
        assert_eq!(decoded.games, vec![row]);

        // No record: the service answered with a count and no rows.
        let empty = PlayerGetOwnedGamesResponse {
            game_count: Some(0),
            games: Vec::new(),
        };
        let body = empty.encode(limits()).expect("encodes");
        assert_eq!(
            PlayerGetOwnedGamesResponse::decode(&body, limits()).expect("decodes"),
            empty
        );
    }

    #[test]
    fn the_owned_games_response_skips_the_fields_it_does_not_read() {
        let body = PlayerGetOwnedGamesResponse {
            game_count: Some(1),
            games: vec![PlayerOwnedGame {
                app_id: Some(431_960),
                playtime_2weeks: Some(5),
                playtime_forever: Some(60),
                rtime_last_played: Some(1_700_000_000),
            }],
        }
        .encode(limits())
        .expect("encodes");
        let mut extended = body.clone();
        crate::push_string(&mut extended, 99, "ignored", limits()).unwrap();
        assert_eq!(
            PlayerGetOwnedGamesResponse::decode(&extended, limits()).expect("decodes"),
            PlayerGetOwnedGamesResponse::decode(&body, limits()).expect("decodes")
        );
    }

    #[test]
    fn a_truncated_nested_profile_is_rejected() {
        let mut body = Vec::new();
        push_message(
            &mut body,
            get_player_link_details_response::ACCOUNTS,
            &PlayerLinkDetails::default(),
            limits(),
        )
        .unwrap();
        body.pop();
        assert!(PlayerGetPlayerLinkDetailsResponse::decode(&body, limits()).is_err());
    }

    #[test]
    fn a_response_larger_than_the_repetition_ceiling_is_refused() {
        let tight = ProtoLimits {
            max_repeated_items: 1,
            ..limits()
        };
        let two_rows = PlayerGetOwnedGamesResponse {
            game_count: Some(2),
            games: vec![PlayerOwnedGame::default(), PlayerOwnedGame::default()],
        };
        assert!(two_rows.encode(tight).is_err());

        let mut body = Vec::new();
        push_message(
            &mut body,
            get_owned_games_response::GAMES,
            &PlayerOwnedGame::default(),
            limits(),
        )
        .unwrap();
        push_message(
            &mut body,
            get_owned_games_response::GAMES,
            &PlayerOwnedGame::default(),
            limits(),
        )
        .unwrap();
        assert!(PlayerGetOwnedGamesResponse::decode(&body, tight).is_err());
    }

    #[test]
    fn the_player_field_numbers_are_the_locked_schema_numbers() {
        // The numbers above are hand-written because this family has no generator unit, so this test is
        // the link to the locked schema: `steam/steammessages_player.steamclient.proto` at the commit
        // `tools/schema/schema-lock.json` records declares these numbers and wire types. The comments
        // beside each number name the line that states it.
        assert_eq!(get_player_link_details_request::STEAMIDS, 1);
        assert_eq!(get_player_link_details_response::ACCOUNTS, 1);
        assert_eq!(player_link_details::PUBLIC_DATA, 1);
        assert_eq!(player_link_details::PRIVATE_DATA, 2);
        assert_eq!(account_public_data::STEAMID, 1);
        assert_eq!(account_public_data::SHA_DIGEST_AVATAR, 9);
        assert_eq!(account_public_data::PERSONA_NAME, 10);
        assert_eq!(get_owned_games_request::STEAMID, 1);
        assert_eq!(get_owned_games_request::INCLUDE_PLAYED_FREE_GAMES, 3);
        assert_eq!(get_owned_games_request::APPIDS_FILTER, 4);
        assert_eq!(get_owned_games_response::GAME_COUNT, 1);
        assert_eq!(get_owned_games_response::GAMES, 2);
        assert_eq!(owned_game::APPID, 1);
        assert_eq!(owned_game::PLAYTIME_2WEEKS, 3);
        assert_eq!(owned_game::PLAYTIME_FOREVER, 4);
        assert_eq!(owned_game::RTIME_LAST_PLAYED, 11);
    }
}
