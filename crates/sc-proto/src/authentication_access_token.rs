//! Independently authored minimal access-token exchange codec; no generated implementation.
//!
//! Public schema provenance: SteamTracking/Protobufs, schema-lock commit
//! `5f5b3a1ad4c12ab2be5a3e3d182a37b8a2bf6565`,
//! `steam/steammessages_auth.steamclient.proto` lines 225-234 (renewal None: lines 37-39),
//! SHA-256 `6a52feb13bb2e5eeae5fe34fa958705384b4d4a59903897e7b68ea8c201ecef1`.
//! Only the no-renewal exchange is supported; unknown fields are skipped, never interpreted.

use super::{
    push_fixed64, push_i32, push_string, read_fixed64, read_i32, validate_limits, Field,
    ProtoError, ProtoLimits, ProtoMessage, Reader, SecretString,
};

/// Independent upper bound for either token, additionally narrowed by caller limits.
pub const MAX_AUTH_ACCESS_TOKEN_BYTES: u64 = 16 * 1024;

fn bounded_limits(mut limits: ProtoLimits) -> Result<ProtoLimits, ProtoError> {
    validate_limits(limits)?;
    limits.max_field_bytes = limits.max_field_bytes.min(MAX_AUTH_ACCESS_TOKEN_BYTES);
    Ok(limits)
}

fn read_secret(field: Field<'_>) -> Result<SecretString, ProtoError> {
    if field.wire_type != 2 {
        return Err(ProtoError::WrongWireType {
            field: field.number,
            expected: 2,
            actual: field.wire_type,
        });
    }
    // Validate before allocating: errors contain neither token bytes nor a source-bearing UTF-8 error.
    let value = std::str::from_utf8(field.value).map_err(|_| ProtoError::InvalidUtf8)?;
    Ok(SecretString::new(value))
}

/// Minimal request for `Authentication.GenerateAccessTokenForApp#1`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GenerateAccessTokenForAppRequest {
    pub refresh_token: Option<SecretString>,
    pub steamid: Option<u64>,
    /// Absent means the schema default None (0). This minimal exchange rejects renewal requests.
    pub renewal_type: Option<i32>,
}

impl ProtoMessage for GenerateAccessTokenForAppRequest {
    const FULL_NAME: &'static str = "CAuthentication_AccessToken_GenerateForApp_Request";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        let limits = bounded_limits(limits)?;
        if self.renewal_type.is_some_and(|value| value != 0) {
            return Err(ProtoError::InvalidValue { field: 3 });
        }
        let mut output = Vec::new();
        if let Some(value) = &self.refresh_token {
            push_string(&mut output, 1, value.expose_secret(), limits)?;
        }
        if let Some(value) = self.steamid {
            push_fixed64(&mut output, 2, value, limits)?;
        }
        if let Some(value) = self.renewal_type {
            push_i32(&mut output, 3, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, bounded_limits(limits)?)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                1 => output.refresh_token = Some(read_secret(field)?),
                2 => output.steamid = Some(read_fixed64(field)?),
                3 => {
                    let value = read_i32(field)?;
                    if value != 0 {
                        return Err(ProtoError::InvalidValue { field: 3 });
                    }
                    output.renewal_type = Some(value);
                }
                _ => {}
            }
        }
        Ok(output)
    }
}

/// Secret-bearing service response. An absent rotated refresh token does not replace stored material.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GenerateAccessTokenForAppResponse {
    pub access_token: Option<SecretString>,
    pub refresh_token: Option<SecretString>,
}

impl ProtoMessage for GenerateAccessTokenForAppResponse {
    const FULL_NAME: &'static str = "CAuthentication_AccessToken_GenerateForApp_Response";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        let limits = bounded_limits(limits)?;
        // Check both lengths before copying any secret to the wire buffer.
        for value in [&self.access_token, &self.refresh_token]
            .into_iter()
            .flatten()
        {
            let length = u64::try_from(value.expose_secret().len())
                .map_err(|_| ProtoError::ArithmeticOverflow)?;
            if length > limits.max_field_bytes {
                return Err(ProtoError::FieldTooLarge {
                    length,
                    limit: limits.max_field_bytes,
                });
            }
        }
        let mut output = Vec::new();
        if let Some(value) = &self.access_token {
            push_string(&mut output, 1, value.expose_secret(), limits)?;
        }
        if let Some(value) = &self.refresh_token {
            push_string(&mut output, 2, value.expose_secret(), limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, bounded_limits(limits)?)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                1 => output.access_token = Some(read_secret(field)?),
                2 => output.refresh_token = Some(read_secret(field)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_tags_fixed64_and_no_renewal_default() {
        let limits = ProtoLimits::default();
        let request = GenerateAccessTokenForAppRequest {
            refresh_token: Some(SecretString::new("synthetic-refresh")),
            steamid: Some(0x0807_0605_0403_0201),
            renewal_type: None,
        };
        let mut expected = b"\x0a\x11synthetic-refresh".to_vec();
        expected.extend_from_slice(&[0x11, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(request.encode(limits).unwrap(), expected);
        assert_eq!(
            GenerateAccessTokenForAppRequest::decode(&expected, limits).unwrap(),
            request
        );
        assert!(GenerateAccessTokenForAppRequest::default()
            .encode(limits)
            .unwrap()
            .is_empty());
        let explicit = GenerateAccessTokenForAppRequest {
            renewal_type: Some(0),
            ..Default::default()
        };
        assert_eq!(explicit.encode(limits).unwrap(), [0x18, 0]);
        assert_eq!(
            GenerateAccessTokenForAppRequest::decode(&[0x18, 0], limits).unwrap(),
            explicit
        );
        assert!(GenerateAccessTokenForAppRequest::decode(&[0x18, 2], limits).is_err());
    }

    #[test]
    fn response_tags_optional_rotation_unknown_fields_and_redaction() {
        let limits = ProtoLimits::default();
        let response = GenerateAccessTokenForAppResponse {
            access_token: Some(SecretString::new("synthetic-access")),
            refresh_token: Some(SecretString::new("synthetic-rotation")),
        };
        let encoded = b"\x0a\x10synthetic-access\x12\x12synthetic-rotation";
        assert_eq!(response.encode(limits).unwrap(), encoded);
        assert_eq!(
            GenerateAccessTokenForAppResponse::decode(encoded, limits).unwrap(),
            response
        );
        let unrotated =
            GenerateAccessTokenForAppResponse::decode(b"\x0a\x01a\x20\x01", limits).unwrap();
        assert!(unrotated.refresh_token.is_none());
        let refresh = response.refresh_token.clone();
        let request = GenerateAccessTokenForAppRequest {
            refresh_token: refresh,
            ..Default::default()
        };
        for debug in [format!("{response:?}"), format!("{request:?}")] {
            assert!(!debug.contains("synthetic-"));
            assert!(debug.contains("REDACTED"));
        }
    }

    #[test]
    fn token_boundary_message_and_field_count_limits() {
        let limits = ProtoLimits::default();
        let response = GenerateAccessTokenForAppResponse {
            access_token: Some(SecretString::new(
                "x".repeat(usize::try_from(MAX_AUTH_ACCESS_TOKEN_BYTES).unwrap()),
            )),
            refresh_token: None,
        };
        let encoded = response.encode(limits).unwrap();
        assert_eq!(
            GenerateAccessTokenForAppResponse::decode(&encoded, limits).unwrap(),
            response
        );
        let too_long = GenerateAccessTokenForAppResponse {
            access_token: Some(SecretString::new(
                "x".repeat(usize::try_from(MAX_AUTH_ACCESS_TOKEN_BYTES).unwrap() + 1),
            )),
            refresh_token: None,
        };
        assert!(matches!(
            too_long.encode(limits),
            Err(ProtoError::FieldTooLarge { .. })
        ));
        let small_message = ProtoLimits {
            max_message_bytes: 1,
            ..limits
        };
        assert!(response.encode(small_message).is_err());
        assert!(GenerateAccessTokenForAppResponse::decode(&encoded, small_message).is_err());
        let one_field = ProtoLimits {
            max_fields: 1,
            ..limits
        };
        assert!(matches!(
            GenerateAccessTokenForAppResponse::decode(b"\x0a\x01a\x12\x01b", one_field),
            Err(ProtoError::TooManyFields { .. })
        ));
    }

    #[test]
    fn truncation_wrong_wire_utf8_and_early_limits_are_typed() {
        let limits = ProtoLimits::default();
        for input in [&b"\x0a\x03ab"[..], &b"\x0a"[..], &b"\x11\x01"[..]] {
            assert!(GenerateAccessTokenForAppRequest::decode(input, limits).is_err());
        }
        assert!(matches!(
            GenerateAccessTokenForAppResponse::decode(&[0x08, 1], limits),
            Err(ProtoError::WrongWireType { .. })
        ));
        assert_eq!(
            GenerateAccessTokenForAppResponse::decode(&[0x0a, 1, 0xff], limits),
            Err(ProtoError::InvalidUtf8)
        );
        // Declared length 16385, without a body: limit rejection must precede truncation/allocation.
        let oversized = [0x0a, 0x81, 0x80, 0x01];
        for error in [
            GenerateAccessTokenForAppRequest::decode(&oversized, limits).unwrap_err(),
            GenerateAccessTokenForAppResponse::decode(&oversized, limits).unwrap_err(),
        ] {
            assert_eq!(
                error,
                ProtoError::FieldTooLarge {
                    length: 16385,
                    limit: 16384
                }
            );
        }
        let tiny = ProtoLimits {
            max_field_bytes: 1,
            ..limits
        };
        let request = GenerateAccessTokenForAppRequest {
            refresh_token: Some(SecretString::new("ab")),
            ..Default::default()
        };
        assert!(matches!(
            request.encode(tiny),
            Err(ProtoError::FieldTooLarge { .. })
        ));
        let response = GenerateAccessTokenForAppResponse {
            access_token: request.refresh_token,
            refresh_token: None,
        };
        assert!(matches!(
            response.encode(tiny),
            Err(ProtoError::FieldTooLarge { .. })
        ));
        assert!(matches!(
            GenerateAccessTokenForAppResponse::decode(b"\x12\x02ab", tiny),
            Err(ProtoError::FieldTooLarge { .. })
        ));
    }
}
