//! Current authenticated-account vote state for a caller-supplied Workshop identity.

use sc_protocol::ProtoPublishedFileVoteSummary;
use sc_workshop::{RetryAdvice, WorkshopError, WorkshopErrorCode, WorkshopResult};

/// SDK-owned business ordinals, not a Steam wire enum.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkshopUserVote {
    None = 0,
    Up = 1,
    Down = 2,
}

/// A single-ID request must receive exactly one matching row. A missing/malformed answer is not no vote.
pub(crate) fn vote_from_summaries(
    item_id: u64,
    summaries: &[ProtoPublishedFileVoteSummary],
) -> WorkshopResult<WorkshopUserVote> {
    let invalid = || {
        WorkshopError::new(
            WorkshopErrorCode::ProviderContractViolation,
            "the vote summary did not contain one valid matching item",
            RetryAdvice::Never,
        )
    };
    let [summary] = summaries else {
        return Err(invalid());
    };
    if item_id == 0 || summary.published_file_id != Some(item_id) {
        return Err(invalid());
    }
    // Optional protobuf bool fields default to false. A matching ID-only row is an actual no-vote answer;
    // an absent row is not. `reported` is deliberately irrelevant to the vote direction.
    match (
        summary.vote_for.unwrap_or(false),
        summary.vote_against.unwrap_or(false),
    ) {
        (false, false) => Ok(WorkshopUserVote::None),
        (true, false) => Ok(WorkshopUserVote::Up),
        (false, true) => Ok(WorkshopUserVote::Down),
        (true, true) => Err(invalid()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> ProtoPublishedFileVoteSummary {
        ProtoPublishedFileVoteSummary {
            published_file_id: Some(u64::MAX),
            ..Default::default()
        }
    }

    #[test]
    fn vote_direction_and_wire_boolean_defaults_are_explicit() {
        assert_eq!(
            vote_from_summaries(u64::MAX, &[row()]).unwrap(),
            WorkshopUserVote::None
        );
        let mut value = row();
        value.vote_for = Some(true);
        assert_eq!(
            vote_from_summaries(u64::MAX, &[value.clone()]).unwrap(),
            WorkshopUserVote::Up
        );
        value.vote_for = Some(false);
        value.vote_against = Some(true);
        assert_eq!(
            vote_from_summaries(u64::MAX, &[value.clone()]).unwrap(),
            WorkshopUserVote::Down
        );
        value.vote_against = Some(false);
        value.reported = Some(true);
        assert_eq!(
            vote_from_summaries(u64::MAX, &[value]).unwrap(),
            WorkshopUserVote::None
        );
    }

    #[test]
    fn absent_wrong_duplicate_or_contradictory_summaries_never_mean_none() {
        assert!(vote_from_summaries(u64::MAX, &[]).is_err());
        assert!(vote_from_summaries(1, &[row()]).is_err());
        assert!(vote_from_summaries(u64::MAX, &[row(), row()]).is_err());
        assert!(vote_from_summaries(0, &[ProtoPublishedFileVoteSummary::default()]).is_err());
        assert!(
            vote_from_summaries(u64::MAX, &[ProtoPublishedFileVoteSummary::default()]).is_err()
        );
        let value = ProtoPublishedFileVoteSummary {
            vote_for: Some(true),
            vote_against: Some(true),
            ..row()
        };
        assert!(vote_from_summaries(u64::MAX, &[value]).is_err());
    }
}
