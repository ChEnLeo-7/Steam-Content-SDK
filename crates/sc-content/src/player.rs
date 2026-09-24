//! The player family's core seam (ADR 0032).
//!
//! The product makes exactly two Steam-facing readings that are not Workshop facts: an account's public
//! profile name and avatar hash, served by `Player.GetPlayerLinkDetails#1`, and the signed-in account's
//! playtime for one App, served by `Player.GetOwnedGames#1`. This module is the platform-neutral seam for
//! both: it holds an injected [`PlayerSource`] rather than a concrete session, maps that source's typed
//! reads onto bounded models, and reports every field through the core's existing [`Field<T>`] states
//! instead of a bare optional.
//!
//! Two properties are deliberate and must not drift:
//!
//! * A playtime row distinguishes *no record* from *played zero minutes*. The service answers a filtered
//!   read with one row or none, so [`PlayerPlaytime::present`] is `false` only when the service returned no
//!   row at all, and a row whose counters are zero keeps `present == true` with a present zero value.
//! * The avatar crosses this seam as the **hash** the service reported, never a URL. Building an avatar URL
//!   is a product rule, exactly as it is on the old path, so the SDK never constructs one.
//!
//! Errors reuse the Workshop family's taxonomy and its mapping from a session probe failure
//! ([`crate::workshop_session::workshop_error`]); this family adds no second error vocabulary. Nothing here
//! is secret: an account id, a persona, a hash, and a minute count are readings under ADR 0020's redaction
//! rule and are never logged or turned into a fixture.

use crate::account_session::{AccountContentProbeError, PlayerSource};
use crate::workshop_session::{probe_error, workshop_error};
use crate::{BoxFuture, SessionProvider};
use sc_protocol::{ProtoPlayerGetOwnedGamesResponse, ProtoPlayerLinkDetails};
use sc_workshop::{
    DataSource, Field, RetryAdvice, WorkshopError, WorkshopErrorCode, WorkshopResult,
};
use std::sync::Arc;

/// Greatest number of account identities one profile read may ask for.
///
/// The product resolves one author at a time, so this ceiling is generous; it exists so a host cannot make
/// a profile read unbounded at the seam as well as at the session.
pub const MAX_PLAYER_ACCOUNT_IDS: usize = 16;

/// The identity and public profile facts one account reported.
///
/// `account_id` is the identity the read was made for, which is also what the response's own `steamid`
/// states when the service reports one. The two profile fields keep the core's four presence states, so a
/// provider that cannot answer a name is distinguishable from one that answered no name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlayerProfile {
    /// The account this profile belongs to.
    pub account_id: u64,
    /// The account's public display name, when the service stated one.
    pub persona_name: Field<String>,
    /// The avatar's content hash as lowercase hexadecimal text, when the service stated one.
    ///
    /// This is a hash and never a URL: the product builds the URL from it.
    pub avatar_hash: Field<String>,
}

/// One App's playtime for the signed-in account.
///
/// `present` is the answer to "does this account have a record for this App at all". The status set this
/// family reports through carries no not-found value, so the difference between *no record* and *played
/// zero minutes* is stated here rather than inferred from a zero counter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlayerPlaytime {
    /// The App this row describes.
    pub app_id: u32,
    /// Whether the account has a record for this App at all.
    pub present: bool,
    /// Total minutes played, when the record states it.
    pub playtime_forever_minutes: Field<u32>,
    /// Minutes played in the last two weeks, when the record states it.
    pub playtime_2weeks_minutes: Field<u32>,
    /// When the account last played, in Unix seconds, when the record states it.
    pub last_played_unix_seconds: Field<u32>,
}

/// The player reads a player facade resolves.
///
/// This is the family's provider boundary: one method per reading, both bounded to what the product needs,
/// and both answering through the Workshop family's error taxonomy rather than a second one. A provider
/// that does not implement a read reports `Unsupported` through the default of every session-backed
/// implementation rather than fabricating an answer.
pub trait PlayerProvider: Send + Sync {
    /// Reads the public profiles of the requested accounts, in request order.
    fn profiles<'a>(
        &'a self,
        account_ids: &'a [u64],
    ) -> BoxFuture<'a, WorkshopResult<Vec<PlayerProfile>>>;

    /// Reads one App's playtime for the signed-in account.
    fn playtime<'a>(&'a self, app_id: u32) -> BoxFuture<'a, WorkshopResult<PlayerPlaytime>>;
}

/// Renders a byte string as lowercase hexadecimal text.
///
/// The service's `sha_digest_avatar` is `bytes`; the product's model holds the hash as text, and the case
/// is fixed so two readings of the same avatar compare equal. This constructs no URL.
fn avatar_hash_text(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        output.push(DIGITS[(byte >> 4) as usize] as char);
        output.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    output
}

/// Maps one account's link details onto the seam's profile model.
///
/// The identity is the account the read was made for; the response's own `steamid` is used when the service
/// reports one, so a service that omitted it still produces the identity the caller asked about. A field
/// the service did not state stays [`Field::Unknown`] rather than becoming an empty string, which is what
/// lets a host render "no persona reported" differently from "an empty persona".
fn profile_from_link_details(details: &ProtoPlayerLinkDetails, requested: u64) -> PlayerProfile {
    let public = details.public_data.as_ref();
    let account_id = public
        .and_then(|data| data.steam_id)
        .filter(|id| *id != 0)
        .unwrap_or(requested);
    let persona_name = match public.and_then(|data| data.persona_name.as_ref()) {
        Some(name) => Field::Value {
            value: name.clone(),
            source: DataSource::UnifiedMessages,
        },
        None => Field::Unknown {
            source: DataSource::UnifiedMessages,
        },
    };
    let avatar_hash = match public.and_then(|data| data.avatar_hash.as_ref()) {
        Some(hash) => Field::Value {
            value: avatar_hash_text(hash),
            source: DataSource::UnifiedMessages,
        },
        None => Field::Unknown {
            source: DataSource::UnifiedMessages,
        },
    };
    PlayerProfile {
        account_id,
        persona_name,
        avatar_hash,
    }
}

/// A playtime counter the service stated as a signed number, mapped to the non-negative minute count.
///
/// A minute count is never negative; a service value below zero is nonsense on this wire and is reported as
/// unknown rather than clamped to zero, because zero is the meaningful "played zero minutes" reading.
fn minutes_field(value: Option<i32>) -> Field<u32> {
    match value.and_then(|minutes| u32::try_from(minutes).ok()) {
        Some(minutes) => Field::Value {
            value: minutes,
            source: DataSource::UnifiedMessages,
        },
        None => Field::Unknown {
            source: DataSource::UnifiedMessages,
        },
    }
}

/// Maps a filtered owned-games response onto the seam's one-App playtime row.
///
/// The request filtered the service to one App, so the first row is the answer. No row at all is the
/// not-found answer this family states as `present == false`; the counters stay unknown because the service
/// stated nothing, which is exactly what keeps *no record* distinct from *played zero minutes*.
fn playtime_from_owned_games(
    response: ProtoPlayerGetOwnedGamesResponse,
    app_id: u32,
) -> PlayerPlaytime {
    let Some(game) = response
        .games
        .iter()
        .find(|game| match game.app_id {
            Some(row_app) => row_app >= 0 && row_app as u32 == app_id,
            None => false,
        })
        .or_else(|| response.games.first())
    else {
        return PlayerPlaytime {
            app_id,
            present: false,
            playtime_forever_minutes: Field::Unknown {
                source: DataSource::UnifiedMessages,
            },
            playtime_2weeks_minutes: Field::Unknown {
                source: DataSource::UnifiedMessages,
            },
            last_played_unix_seconds: Field::Unknown {
                source: DataSource::UnifiedMessages,
            },
        };
    };
    PlayerPlaytime {
        app_id,
        present: true,
        playtime_forever_minutes: minutes_field(game.playtime_forever),
        playtime_2weeks_minutes: minutes_field(game.playtime_2weeks),
        last_played_unix_seconds: match game.rtime_last_played {
            Some(seconds) => Field::Value {
                value: seconds,
                source: DataSource::UnifiedMessages,
            },
            None => Field::Unknown {
                source: DataSource::UnifiedMessages,
            },
        },
    }
}

/// The error a caller input this family cannot serve reports.
fn invalid_input(summary: &'static str) -> WorkshopError {
    WorkshopError::new(WorkshopErrorCode::InvalidInput, summary, RetryAdvice::Never)
}

/// Adapts an injected session to the player reads the facade needs.
///
/// The composition root uses this so a host that supplies one session gets one player interface: the reads
/// are part of the session contract, and a session that does not implement one reports it as unsupported
/// rather than inventing an answer.
pub struct SessionPlayerSource {
    session: Arc<dyn SessionProvider>,
}

impl SessionPlayerSource {
    /// Wraps an injected session.
    pub fn new(session: Arc<dyn SessionProvider>) -> Self {
        Self { session }
    }
}

impl PlayerSource for SessionPlayerSource {
    fn player_link_details<'a>(
        &'a self,
        account_ids: &'a [u64],
    ) -> BoxFuture<'a, Result<Vec<ProtoPlayerLinkDetails>, AccountContentProbeError>> {
        Box::pin(async move {
            self.session
                .player_link_details(account_ids)
                .await
                .map_err(probe_error)
        })
    }

    fn owned_games<'a>(
        &'a self,
        app_id: u32,
    ) -> BoxFuture<'a, Result<ProtoPlayerGetOwnedGamesResponse, AccountContentProbeError>> {
        Box::pin(async move { self.session.owned_games(app_id).await.map_err(probe_error) })
    }
}

/// A player provider whose reads come from the real session.
pub struct SessionPlayerProvider<S: PlayerSource + ?Sized> {
    source: Arc<S>,
}

impl<S: PlayerSource + ?Sized> SessionPlayerProvider<S> {
    /// Creates a provider over an injected player source.
    pub fn new(source: Arc<S>) -> Self {
        Self { source }
    }

    /// Returns the injected source.
    pub fn source(&self) -> &Arc<S> {
        &self.source
    }
}

impl<S: PlayerSource + ?Sized> PlayerProvider for SessionPlayerProvider<S> {
    fn profiles<'a>(
        &'a self,
        account_ids: &'a [u64],
    ) -> BoxFuture<'a, WorkshopResult<Vec<PlayerProfile>>> {
        Box::pin(async move {
            if account_ids.is_empty() {
                return Err(invalid_input(
                    "a player profile read needs at least one account",
                ));
            }
            if account_ids.len() > MAX_PLAYER_ACCOUNT_IDS {
                return Err(WorkshopError::new(
                    WorkshopErrorCode::LimitExceeded,
                    "a player profile read asks for too many accounts",
                    RetryAdvice::Never,
                ));
            }
            if account_ids.iter().any(|account_id| *account_id == 0) {
                return Err(invalid_input(
                    "a player profile read needs non-zero accounts",
                ));
            }
            let accounts = self
                .source
                .player_link_details(account_ids)
                .await
                .map_err(workshop_error)?;
            Ok(accounts
                .iter()
                .zip(account_ids.iter())
                .map(|(details, requested)| profile_from_link_details(details, *requested))
                .collect())
        })
    }

    fn playtime<'a>(&'a self, app_id: u32) -> BoxFuture<'a, WorkshopResult<PlayerPlaytime>> {
        Box::pin(async move {
            if app_id == 0 {
                return Err(invalid_input("a player playtime read needs a non-zero app"));
            }
            let response = self
                .source
                .owned_games(app_id)
                .await
                .map_err(workshop_error)?;
            Ok(playtime_from_owned_games(response, app_id))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account_session::AccountContentProbeCause;
    use sc_protocol::{ProtoPlayerAccountPublicData, ProtoPlayerOwnedGame};
    use std::sync::Mutex;

    /// A synthetic account identity below Steam's individual-account range, so no real account owns it.
    /// Never a real account id, name, or avatar.
    const SYNTHETIC_ACCOUNT: u64 = 76_561_197_000_000_001;

    /// A synthetic persona, never a real account's display name.
    const SYNTHETIC_PERSONA: &str = "Synthetic Persona";

    /// A synthetic avatar hash, not a real account's avatar digest.
    const SYNTHETIC_AVATAR: [u8; 20] = [0x5a; 20];

    /// A synthetic source whose two reads are fixed by the test.
    struct SyntheticPlayerSource {
        accounts: Vec<ProtoPlayerLinkDetails>,
        playtime: Result<ProtoPlayerGetOwnedGamesResponse, AccountContentProbeCause>,
        seen_apps: Mutex<Vec<u32>>,
    }

    impl SyntheticPlayerSource {
        fn with(response: ProtoPlayerGetOwnedGamesResponse) -> Self {
            Self {
                accounts: vec![ProtoPlayerLinkDetails {
                    public_data: Some(ProtoPlayerAccountPublicData {
                        steam_id: Some(SYNTHETIC_ACCOUNT),
                        avatar_hash: Some(SYNTHETIC_AVATAR.to_vec()),
                        persona_name: Some(SYNTHETIC_PERSONA.to_owned()),
                    }),
                }],
                playtime: Ok(response),
                seen_apps: Mutex::new(Vec::new()),
            }
        }
    }

    impl PlayerSource for SyntheticPlayerSource {
        fn player_link_details<'a>(
            &'a self,
            _account_ids: &'a [u64],
        ) -> BoxFuture<'a, Result<Vec<ProtoPlayerLinkDetails>, AccountContentProbeError>> {
            Box::pin(async move { Ok(self.accounts.clone()) })
        }

        fn owned_games<'a>(
            &'a self,
            app_id: u32,
        ) -> BoxFuture<'a, Result<ProtoPlayerGetOwnedGamesResponse, AccountContentProbeError>>
        {
            self.seen_apps.lock().unwrap().push(app_id);
            let answer = match &self.playtime {
                Ok(response) => Ok(response.clone()),
                Err(cause) => Err(AccountContentProbeError {
                    stage: crate::AccountContentProbeStage::PublishedFileDetails,
                    cause: *cause,
                    result: None,
                    product_info_pages_received: None,
                    product_info_response_pending: None,
                    product_info_diagnostics: None,
                }),
            };
            Box::pin(async move { answer })
        }
    }

    fn provider_for(
        response: ProtoPlayerGetOwnedGamesResponse,
    ) -> SessionPlayerProvider<SyntheticPlayerSource> {
        SessionPlayerProvider::new(Arc::new(SyntheticPlayerSource::with(response)))
    }

    fn one_row(playtime_forever: i32) -> ProtoPlayerGetOwnedGamesResponse {
        ProtoPlayerGetOwnedGamesResponse {
            game_count: Some(1),
            games: vec![ProtoPlayerOwnedGame {
                app_id: Some(431_960),
                playtime_2weeks: Some(0),
                playtime_forever: Some(playtime_forever),
                rtime_last_played: Some(1_700_000_000),
            }],
        }
    }

    #[tokio::test]
    async fn a_profile_reports_the_persona_and_avatar_hash_as_text() {
        let provider = provider_for(one_row(0));
        let profiles = provider
            .profiles(&[SYNTHETIC_ACCOUNT])
            .await
            .expect("a profile read answers");
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].account_id, SYNTHETIC_ACCOUNT);
        assert_eq!(
            profiles[0].persona_name,
            Field::Value {
                value: SYNTHETIC_PERSONA.to_owned(),
                source: DataSource::UnifiedMessages,
            }
        );
        // The avatar crosses the seam as lowercase hexadecimal text, never a URL.
        assert_eq!(
            profiles[0].avatar_hash,
            Field::Value {
                value: "5a".repeat(20),
                source: DataSource::UnifiedMessages,
            }
        );
        let Field::Value { value, .. } = &profiles[0].avatar_hash else {
            panic!("the synthetic avatar is present");
        };
        assert!(!value.contains("http"), "an avatar hash is never a URL");
    }

    #[tokio::test]
    async fn an_absent_persona_is_unknown_rather_than_empty() {
        let mut source = SyntheticPlayerSource::with(one_row(0));
        source.accounts = vec![ProtoPlayerLinkDetails {
            public_data: Some(ProtoPlayerAccountPublicData {
                steam_id: Some(SYNTHETIC_ACCOUNT),
                avatar_hash: None,
                persona_name: None,
            }),
        }];
        let provider = SessionPlayerProvider::new(Arc::new(source));
        let profiles = provider
            .profiles(&[SYNTHETIC_ACCOUNT])
            .await
            .expect("a profile read answers");
        assert!(matches!(
            profiles[0].persona_name,
            Field::Unknown {
                source: DataSource::UnifiedMessages
            }
        ));
        assert!(matches!(profiles[0].avatar_hash, Field::Unknown { .. }));
    }

    #[tokio::test]
    async fn a_zero_playtime_row_is_present_and_a_missing_row_is_not() {
        let provider = provider_for(one_row(0));
        let row = provider.playtime(431_960).await.expect("a playtime read");
        assert!(
            row.present,
            "a returned row is a record even at zero minutes"
        );
        assert_eq!(
            row.playtime_forever_minutes,
            Field::Value {
                value: 0,
                source: DataSource::UnifiedMessages,
            }
        );

        // No record: the service answered with a count and no rows.
        let provider = provider_for(ProtoPlayerGetOwnedGamesResponse {
            game_count: Some(0),
            games: Vec::new(),
        });
        let row = provider.playtime(431_960).await.expect("a playtime read");
        assert!(!row.present);
        assert!(matches!(
            row.playtime_forever_minutes,
            Field::Unknown { .. }
        ));
    }

    #[tokio::test]
    async fn a_playtime_failure_reuses_the_workshop_error_mapping() {
        // A transport cause is the retryable reading the Workshop mapping already states.
        for cause in [
            AccountContentProbeCause::RemoteClosed,
            AccountContentProbeCause::ReadTimeout,
        ] {
            let mut source = SyntheticPlayerSource::with(one_row(1));
            source.playtime = Err(cause);
            let provider = SessionPlayerProvider::new(Arc::new(source));
            let error = provider
                .playtime(431_960)
                .await
                .expect_err("the read failed");
            assert_eq!(error.code, WorkshopErrorCode::TemporarilyUnavailable);
            assert!(error.retry.is_automatic());
        }
        // An access refusal is never retried, and it is not reported as a transport problem.
        let mut source = SyntheticPlayerSource::with(one_row(1));
        source.playtime = Err(AccountContentProbeCause::PicsTokenDenied);
        let provider = SessionPlayerProvider::new(Arc::new(source));
        let error = provider
            .playtime(431_960)
            .await
            .expect_err("the read failed");
        assert_eq!(error.code, WorkshopErrorCode::AccessDenied);
        assert_eq!(error.retry, RetryAdvice::Never);
    }

    #[tokio::test]
    async fn a_caller_error_is_refused_before_the_source_is_consulted() {
        let provider = provider_for(one_row(0));
        assert_eq!(
            provider.profiles(&[]).await.expect_err("empty read").code,
            WorkshopErrorCode::InvalidInput
        );
        assert_eq!(
            provider
                .profiles(&[0])
                .await
                .expect_err("zero account")
                .code,
            WorkshopErrorCode::InvalidInput
        );
        assert_eq!(
            provider.playtime(0).await.expect_err("zero app").code,
            WorkshopErrorCode::InvalidInput
        );
        let too_many = vec![SYNTHETIC_ACCOUNT; MAX_PLAYER_ACCOUNT_IDS + 1];
        assert_eq!(
            provider
                .profiles(&too_many)
                .await
                .expect_err("too many accounts")
                .code,
            WorkshopErrorCode::LimitExceeded
        );
    }
}
