//! Bounded known-ID vote-summary codecs, independently authored from the approved schema.
//!
//! Source: SteamTracking/Protobufs commit `5f5b3a1ad4c12ab2be5a3e3d182a37b8a2bf6565`,
//! `steam/steammessages_publishedfile.steamclient.proto`, SHA-256
//! `2f7349b672a9bce94fd6015e9ab12fffa774e551379187212405bb2f283b9f85`, lines 669–681.
//! These messages are in the locked import closure but not selected by the metadata generator.
//! The wire has booleans, not a vote enum; interpretation belongs to the application core.

use crate::{
    push_bool, push_fixed64, push_message, read_bool, read_fixed64, read_nested, repeated_count,
    reserve_repeated, validate_limits, ProtoError, ProtoLimits, ProtoMessage, Reader,
};

const PUBLISHEDFILEIDS: u32 = 1;
const SUMMARIES: u32 = 1;
const PUBLISHEDFILEID: u32 = 1;
const VOTE_FOR: u32 = 2;
const VOTE_AGAINST: u32 = 3;
const REPORTED: u32 = 4;

/// Candidate identities, not a request to enumerate the account's voted files.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileGetUserVoteSummaryRequest {
    pub published_file_ids: Vec<u64>,
}

impl ProtoMessage for PublishedFileGetUserVoteSummaryRequest {
    const FULL_NAME: &'static str = "CPublishedFile_GetUserVoteSummary_Request";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.published_file_ids.len(), limits)?;
        let mut output = Vec::new();
        for id in &self.published_file_ids {
            push_fixed64(&mut output, PUBLISHEDFILEIDS, *id, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut value = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == PUBLISHEDFILEIDS {
                reserve_repeated(&mut value.published_file_ids, limits)?;
                value.published_file_ids.push(read_fixed64(field)?);
            }
        }
        Ok(value)
    }
}

/// One summary. Optional booleans retain presence; their protobuf defaults are false.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileVoteSummary {
    pub published_file_id: Option<u64>,
    pub vote_for: Option<bool>,
    pub vote_against: Option<bool>,
    pub reported: Option<bool>,
}

impl ProtoMessage for PublishedFileVoteSummary {
    const FULL_NAME: &'static str = "CPublishedFile_GetUserVoteSummary_Response.VoteSummary";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(id) = self.published_file_id {
            push_fixed64(&mut output, PUBLISHEDFILEID, id, limits)?;
        }
        for (number, value) in [
            (VOTE_FOR, self.vote_for),
            (VOTE_AGAINST, self.vote_against),
            (REPORTED, self.reported),
        ] {
            if let Some(value) = value {
                push_bool(&mut output, number, value, limits)?;
            }
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut value = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                PUBLISHEDFILEID => value.published_file_id = Some(read_fixed64(field)?),
                VOTE_FOR => value.vote_for = Some(read_bool(field)?),
                VOTE_AGAINST => value.vote_against = Some(read_bool(field)?),
                REPORTED => value.reported = Some(read_bool(field)?),
                _ => {}
            }
        }
        Ok(value)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedFileGetUserVoteSummaryResponse {
    pub summaries: Vec<PublishedFileVoteSummary>,
}

impl ProtoMessage for PublishedFileGetUserVoteSummaryResponse {
    const FULL_NAME: &'static str = "CPublishedFile_GetUserVoteSummary_Response";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.summaries.len(), limits)?;
        let mut output = Vec::new();
        for summary in &self.summaries {
            push_message(&mut output, SUMMARIES, summary, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut value = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == SUMMARIES {
                reserve_repeated(&mut value.summaries, limits)?;
                value.summaries.push(read_nested(field, limits)?);
            }
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_id_request_uses_fixed64_and_preserves_high_ids() {
        let request = PublishedFileGetUserVoteSummaryRequest {
            published_file_ids: vec![u64::MAX],
        };
        let wire = request.encode(ProtoLimits::default()).unwrap();
        assert_eq!(wire, [0x09, 255, 255, 255, 255, 255, 255, 255, 255]);
        assert_eq!(
            PublishedFileGetUserVoteSummaryRequest::decode(&wire, ProtoLimits::default()).unwrap(),
            request
        );
        assert!(
            PublishedFileGetUserVoteSummaryRequest::decode(&[0x08, 1], ProtoLimits::default())
                .is_err()
        );
    }

    #[test]
    fn summaries_keep_presence_and_reported_is_not_a_vote() {
        let response = PublishedFileGetUserVoteSummaryResponse {
            summaries: vec![PublishedFileVoteSummary {
                published_file_id: Some(u64::MAX),
                vote_for: Some(false),
                vote_against: Some(true),
                reported: Some(true),
            }],
        };
        let wire = response.encode(ProtoLimits::default()).unwrap();
        assert_eq!(
            PublishedFileGetUserVoteSummaryResponse::decode(&wire, ProtoLimits::default()).unwrap(),
            response
        );
        assert_eq!(
            PublishedFileVoteSummary::decode(&[], ProtoLimits::default()).unwrap(),
            PublishedFileVoteSummary::default()
        );
        assert!(PublishedFileGetUserVoteSummaryResponse::decode(
            &wire[..wire.len() - 1],
            ProtoLimits::default()
        )
        .is_err());
        let limits = ProtoLimits {
            max_repeated_items: 1,
            ..ProtoLimits::default()
        };
        let two = PublishedFileGetUserVoteSummaryResponse {
            summaries: vec![PublishedFileVoteSummary::default(); 2],
        };
        let wire = two.encode(ProtoLimits::default()).unwrap();
        assert!(two.encode(limits).is_err());
        assert!(PublishedFileGetUserVoteSummaryResponse::decode(&wire, limits).is_err());
    }
}
