//! Bounded modern Steam Authentication service messages.
//!
//! The message layout is generated from the pinned schema, while this module owns the small
//! runtime codec and the protocol-neutral names used by the authentication client. Secrets are
//! represented by [`SecretString`] and never appear in `Debug` output.

use super::{
    generated::authentication as fields, push_bool, push_bytes_field, push_fixed32, push_fixed64,
    push_i32, push_message, push_string, push_u32, push_u64, read_bool, read_bytes, read_fixed32,
    read_fixed64, read_i32, read_string, read_u32, read_u64, repeated_count, validate_limits,
    ProtoError, ProtoLimits, ProtoMessage, Reader, SecretString,
};
use std::fmt;

pub const AUTHENTICATION_SERVICE: &str = "Authentication";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum AuthTokenPlatformType {
    Unknown = 0,
    SteamClient = 1,
    WebBrowser = 2,
    MobileApp = 3,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum AuthSessionGuardType {
    Unknown = 0,
    None = 1,
    EmailCode = 2,
    DeviceCode = 3,
    DeviceConfirmation = 4,
    EmailConfirmation = 5,
    MachineToken = 6,
    LegacyMachineAuth = 7,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum SessionPersistence {
    Invalid = -1,
    Ephemeral = 0,
    Persistent = 1,
}

fn auth_enum(value: i32) -> Result<i32, ProtoError> {
    if !(-1..=7).contains(&value) {
        return Err(ProtoError::InvalidValue { field: 0 });
    }
    Ok(value)
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GetPasswordRsaPublicKeyRequest {
    pub account_name: Option<String>,
}

impl ProtoMessage for GetPasswordRsaPublicKeyRequest {
    const FULL_NAME: &'static str = "CAuthentication_GetPasswordRSAPublicKey_Request";
    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(value) = &self.account_name {
            push_string(
                &mut output,
                fields::c_authentication_get_password_rsapublic_key_request::ACCOUNT_NAME,
                value,
                limits,
            )?;
        }
        Ok(output)
    }
    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            if field.number
                == fields::c_authentication_get_password_rsapublic_key_request::ACCOUNT_NAME
            {
                output.account_name = Some(read_string(field)?);
            }
        }
        Ok(output)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GetPasswordRsaPublicKeyResponse {
    pub publickey_mod: Option<String>,
    pub publickey_exp: Option<String>,
    pub timestamp: Option<u64>,
}

impl ProtoMessage for GetPasswordRsaPublicKeyResponse {
    const FULL_NAME: &'static str = "CAuthentication_GetPasswordRSAPublicKey_Response";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(value) = &self.publickey_mod {
            push_string(
                &mut output,
                fields::c_authentication_get_password_rsapublic_key_response::PUBLICKEY_MOD,
                value,
                limits,
            )?;
        }
        if let Some(value) = &self.publickey_exp {
            push_string(
                &mut output,
                fields::c_authentication_get_password_rsapublic_key_response::PUBLICKEY_EXP,
                value,
                limits,
            )?;
        }
        if let Some(value) = self.timestamp {
            push_u64(
                &mut output,
                fields::c_authentication_get_password_rsapublic_key_response::TIMESTAMP,
                value,
                limits,
            )?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            match field.number {
                fields::c_authentication_get_password_rsapublic_key_response::PUBLICKEY_MOD => {
                    output.publickey_mod = Some(read_string(field)?)
                }
                fields::c_authentication_get_password_rsapublic_key_response::PUBLICKEY_EXP => {
                    output.publickey_exp = Some(read_string(field)?)
                }
                fields::c_authentication_get_password_rsapublic_key_response::TIMESTAMP => {
                    output.timestamp = Some(read_u64(field)?)
                }
                _ => {}
            }
        }
        Ok(output)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AuthenticationDeviceDetails {
    pub device_friendly_name: Option<String>,
    pub platform_type: Option<i32>,
    pub os_type: Option<i32>,
    pub gaming_device_type: Option<u32>,
    pub client_count: Option<u32>,
    pub machine_id: Option<Vec<u8>>,
    pub app_type: Option<i32>,
}

impl ProtoMessage for AuthenticationDeviceDetails {
    const FULL_NAME: &'static str = "CAuthentication_DeviceDetails";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        use fields::c_authentication_device_details as f;
        if let Some(value) = &self.device_friendly_name {
            push_string(&mut output, f::DEVICE_FRIENDLY_NAME, value, limits)?;
        }
        if let Some(value) = self.platform_type {
            push_i32(&mut output, f::PLATFORM_TYPE, value, limits)?;
        }
        if let Some(value) = self.os_type {
            push_i32(&mut output, f::OS_TYPE, value, limits)?;
        }
        if let Some(value) = self.gaming_device_type {
            push_u32(&mut output, f::GAMING_DEVICE_TYPE, value, limits)?;
        }
        if let Some(value) = self.client_count {
            push_u32(&mut output, f::CLIENT_COUNT, value, limits)?;
        }
        if let Some(value) = &self.machine_id {
            push_bytes_field(&mut output, f::MACHINE_ID, value, limits)?;
        }
        if let Some(value) = self.app_type {
            push_i32(&mut output, f::APP_TYPE, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        use fields::c_authentication_device_details as f;
        while let Some(field) = reader.next()? {
            match field.number {
                f::DEVICE_FRIENDLY_NAME => output.device_friendly_name = Some(read_string(field)?),
                f::PLATFORM_TYPE => output.platform_type = Some(auth_enum(read_i32(field)?)?),
                f::OS_TYPE => output.os_type = Some(read_i32(field)?),
                f::GAMING_DEVICE_TYPE => output.gaming_device_type = Some(read_u32(field)?),
                f::CLIENT_COUNT => output.client_count = Some(read_u32(field)?),
                f::MACHINE_ID => output.machine_id = Some(read_bytes(field, limits)?),
                f::APP_TYPE => output.app_type = Some(read_i32(field)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AuthenticationAllowedConfirmation {
    pub confirmation_type: Option<i32>,
    pub associated_message: Option<String>,
}

impl ProtoMessage for AuthenticationAllowedConfirmation {
    const FULL_NAME: &'static str = "CAuthentication_AllowedConfirmation";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        use fields::c_authentication_allowed_confirmation as f;
        if let Some(value) = self.confirmation_type {
            push_i32(&mut output, f::CONFIRMATION_TYPE, value, limits)?;
        }
        if let Some(value) = &self.associated_message {
            push_string(&mut output, f::ASSOCIATED_MESSAGE, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        use fields::c_authentication_allowed_confirmation as f;
        while let Some(field) = reader.next()? {
            match field.number {
                f::CONFIRMATION_TYPE => {
                    output.confirmation_type = Some(auth_enum(read_i32(field)?)?)
                }
                f::ASSOCIATED_MESSAGE => output.associated_message = Some(read_string(field)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BeginAuthSessionViaCredentialsRequest {
    pub device_friendly_name: Option<String>,
    pub account_name: Option<String>,
    pub encrypted_password: Option<SecretString>,
    pub encryption_timestamp: Option<u64>,
    pub remember_login: Option<bool>,
    pub platform_type: Option<i32>,
    pub persistence: Option<i32>,
    pub website_id: Option<String>,
    pub device_details: Option<AuthenticationDeviceDetails>,
    pub guard_data: Option<SecretString>,
    pub language: Option<u32>,
    pub qos_level: Option<i32>,
}

impl ProtoMessage for BeginAuthSessionViaCredentialsRequest {
    const FULL_NAME: &'static str = "CAuthentication_BeginAuthSessionViaCredentials_Request";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        use fields::c_authentication_begin_auth_session_via_credentials_request as f;
        if let Some(value) = &self.device_friendly_name {
            push_string(&mut output, f::DEVICE_FRIENDLY_NAME, value, limits)?;
        }
        if let Some(value) = &self.account_name {
            push_string(&mut output, f::ACCOUNT_NAME, value, limits)?;
        }
        if let Some(value) = &self.encrypted_password {
            push_string(
                &mut output,
                f::ENCRYPTED_PASSWORD,
                value.expose_secret(),
                limits,
            )?;
        }
        if let Some(value) = self.encryption_timestamp {
            push_u64(&mut output, f::ENCRYPTION_TIMESTAMP, value, limits)?;
        }
        if let Some(value) = self.remember_login {
            push_bool(&mut output, f::REMEMBER_LOGIN, value, limits)?;
        }
        if let Some(value) = self.platform_type {
            push_i32(&mut output, f::PLATFORM_TYPE, value, limits)?;
        }
        if let Some(value) = self.persistence {
            push_i32(&mut output, f::PERSISTENCE, value, limits)?;
        }
        if let Some(value) = &self.website_id {
            push_string(&mut output, f::WEBSITE_ID, value, limits)?;
        }
        if let Some(value) = &self.device_details {
            push_message(&mut output, f::DEVICE_DETAILS, value, limits)?;
        }
        if let Some(value) = &self.guard_data {
            push_string(&mut output, f::GUARD_DATA, value.expose_secret(), limits)?;
        }
        if let Some(value) = self.language {
            push_u32(&mut output, f::LANGUAGE, value, limits)?;
        }
        if let Some(value) = self.qos_level {
            push_i32(&mut output, f::QOS_LEVEL, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        use fields::c_authentication_begin_auth_session_via_credentials_request as f;
        while let Some(field) = reader.next()? {
            match field.number {
                f::DEVICE_FRIENDLY_NAME => output.device_friendly_name = Some(read_string(field)?),
                f::ACCOUNT_NAME => output.account_name = Some(read_string(field)?),
                f::ENCRYPTED_PASSWORD => {
                    output.encrypted_password = Some(SecretString::new(read_string(field)?))
                }
                f::ENCRYPTION_TIMESTAMP => output.encryption_timestamp = Some(read_u64(field)?),
                f::REMEMBER_LOGIN => output.remember_login = Some(read_bool(field)?),
                f::PLATFORM_TYPE => output.platform_type = Some(auth_enum(read_i32(field)?)?),
                f::PERSISTENCE => output.persistence = Some(auth_enum(read_i32(field)?)?),
                f::WEBSITE_ID => output.website_id = Some(read_string(field)?),
                f::DEVICE_DETAILS => {
                    output.device_details =
                        Some(AuthenticationDeviceDetails::decode(field.value, limits)?)
                }
                f::GUARD_DATA => output.guard_data = Some(SecretString::new(read_string(field)?)),
                f::LANGUAGE => output.language = Some(read_u32(field)?),
                f::QOS_LEVEL => output.qos_level = Some(read_i32(field)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BeginAuthSessionViaCredentialsResponse {
    pub client_id: Option<u64>,
    pub request_id: Option<Vec<u8>>,
    pub interval: Option<f32>,
    pub allowed_confirmations: Vec<AuthenticationAllowedConfirmation>,
    pub steamid: Option<u64>,
    pub weak_token: Option<SecretString>,
    pub agreement_session_url: Option<String>,
    pub extended_error_message: Option<String>,
}

impl ProtoMessage for BeginAuthSessionViaCredentialsResponse {
    const FULL_NAME: &'static str = "CAuthentication_BeginAuthSessionViaCredentials_Response";

    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        repeated_count(self.allowed_confirmations.len(), limits)?;
        let mut output = Vec::new();
        use fields::c_authentication_begin_auth_session_via_credentials_response as f;
        if let Some(value) = self.client_id {
            push_u64(&mut output, f::CLIENT_ID, value, limits)?;
        }
        if let Some(value) = &self.request_id {
            push_bytes_field(&mut output, f::REQUEST_ID, value, limits)?;
        }
        if let Some(value) = self.interval {
            push_fixed32(&mut output, f::INTERVAL, value.to_bits(), limits)?;
        }
        for value in &self.allowed_confirmations {
            push_message(&mut output, f::ALLOWED_CONFIRMATIONS, value, limits)?;
        }
        if let Some(value) = self.steamid {
            push_u64(&mut output, f::STEAMID, value, limits)?;
        }
        if let Some(value) = &self.weak_token {
            push_string(&mut output, f::WEAK_TOKEN, value.expose_secret(), limits)?;
        }
        if let Some(value) = &self.agreement_session_url {
            push_string(&mut output, f::AGREEMENT_SESSION_URL, value, limits)?;
        }
        if let Some(value) = &self.extended_error_message {
            push_string(&mut output, f::EXTENDED_ERROR_MESSAGE, value, limits)?;
        }
        Ok(output)
    }

    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        use fields::c_authentication_begin_auth_session_via_credentials_response as f;
        while let Some(field) = reader.next()? {
            match field.number {
                f::CLIENT_ID => output.client_id = Some(read_u64(field)?),
                f::REQUEST_ID => output.request_id = Some(read_bytes(field, limits)?),
                f::INTERVAL => output.interval = Some(f32::from_bits(read_fixed32(field)?)),
                f::ALLOWED_CONFIRMATIONS => {
                    repeated_count(output.allowed_confirmations.len().saturating_add(1), limits)?;
                    output
                        .allowed_confirmations
                        .push(AuthenticationAllowedConfirmation::decode(
                            field.value,
                            limits,
                        )?);
                }
                f::STEAMID => output.steamid = Some(read_u64(field)?),
                f::WEAK_TOKEN => output.weak_token = Some(SecretString::new(read_string(field)?)),
                f::AGREEMENT_SESSION_URL => {
                    output.agreement_session_url = Some(read_string(field)?)
                }
                f::EXTENDED_ERROR_MESSAGE => {
                    output.extended_error_message = Some(read_string(field)?)
                }
                _ => {}
            }
        }
        Ok(output)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct UpdateAuthSessionWithSteamGuardCodeRequest {
    pub client_id: Option<u64>,
    pub steamid: Option<u64>,
    pub code: Option<String>,
    pub code_type: Option<i32>,
}

impl ProtoMessage for UpdateAuthSessionWithSteamGuardCodeRequest {
    const FULL_NAME: &'static str = "CAuthentication_UpdateAuthSessionWithSteamGuardCode_Request";
    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        use fields::c_authentication_update_auth_session_with_steam_guard_code_request as f;
        if let Some(value) = self.client_id {
            push_u64(&mut output, f::CLIENT_ID, value, limits)?;
        }
        if let Some(value) = self.steamid {
            push_fixed64(&mut output, f::STEAMID, value, limits)?;
        }
        if let Some(value) = &self.code {
            push_string(&mut output, f::CODE, value, limits)?;
        }
        if let Some(value) = self.code_type {
            push_i32(&mut output, f::CODE_TYPE, value, limits)?;
        }
        Ok(output)
    }
    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        use fields::c_authentication_update_auth_session_with_steam_guard_code_request as f;
        while let Some(field) = reader.next()? {
            match field.number {
                f::CLIENT_ID => output.client_id = Some(read_u64(field)?),
                f::STEAMID => output.steamid = Some(read_fixed64(field)?),
                f::CODE => output.code = Some(read_string(field)?),
                f::CODE_TYPE => output.code_type = Some(auth_enum(read_i32(field)?)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct UpdateAuthSessionWithSteamGuardCodeResponse {
    pub agreement_session_url: Option<String>,
}

impl ProtoMessage for UpdateAuthSessionWithSteamGuardCodeResponse {
    const FULL_NAME: &'static str = "CAuthentication_UpdateAuthSessionWithSteamGuardCode_Response";
    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        let mut output = Vec::new();
        if let Some(value) = &self.agreement_session_url {
            push_string(&mut output, fields::c_authentication_update_auth_session_with_steam_guard_code_response::AGREEMENT_SESSION_URL, value, limits)?;
        }
        Ok(output)
    }
    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        while let Some(field) = reader.next()? {
            if field.number == fields::c_authentication_update_auth_session_with_steam_guard_code_response::AGREEMENT_SESSION_URL {
                output.agreement_session_url = Some(read_string(field)?);
            }
        }
        Ok(output)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PollAuthSessionStatusRequest {
    pub client_id: Option<u64>,
    pub request_id: Option<Vec<u8>>,
    pub token_to_revoke: Option<u64>,
}

impl ProtoMessage for PollAuthSessionStatusRequest {
    const FULL_NAME: &'static str = "CAuthentication_PollAuthSessionStatus_Request";
    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        use fields::c_authentication_poll_auth_session_status_request as f;
        let mut output = Vec::new();
        if let Some(value) = self.client_id {
            push_u64(&mut output, f::CLIENT_ID, value, limits)?;
        }
        if let Some(value) = &self.request_id {
            push_bytes_field(&mut output, f::REQUEST_ID, value, limits)?;
        }
        if let Some(value) = self.token_to_revoke {
            push_fixed64(&mut output, f::TOKEN_TO_REVOKE, value, limits)?;
        }
        Ok(output)
    }
    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        use fields::c_authentication_poll_auth_session_status_request as f;
        while let Some(field) = reader.next()? {
            match field.number {
                f::CLIENT_ID => output.client_id = Some(read_u64(field)?),
                f::REQUEST_ID => output.request_id = Some(read_bytes(field, limits)?),
                f::TOKEN_TO_REVOKE => output.token_to_revoke = Some(read_fixed64(field)?),
                _ => {}
            }
        }
        Ok(output)
    }
}

#[derive(Clone, Default, Eq, PartialEq)]
pub struct PollAuthSessionStatusResponse {
    pub new_client_id: Option<u64>,
    pub new_challenge_url: Option<String>,
    pub refresh_token: Option<SecretString>,
    pub access_token: Option<SecretString>,
    pub had_remote_interaction: Option<bool>,
    pub account_name: Option<String>,
    pub new_guard_data: Option<SecretString>,
    pub agreement_session_url: Option<String>,
}

impl fmt::Debug for PollAuthSessionStatusResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PollAuthSessionStatusResponse")
            .field("new_client_id", &self.new_client_id)
            .field("new_challenge_url", &self.new_challenge_url)
            .field("refresh_token", &self.refresh_token)
            .field("access_token", &self.access_token)
            .field("had_remote_interaction", &self.had_remote_interaction)
            .field("account_name", &self.account_name)
            .field("new_guard_data", &self.new_guard_data)
            .field("agreement_session_url", &self.agreement_session_url)
            .finish()
    }
}

impl ProtoMessage for PollAuthSessionStatusResponse {
    const FULL_NAME: &'static str = "CAuthentication_PollAuthSessionStatus_Response";
    fn encode(&self, limits: ProtoLimits) -> Result<Vec<u8>, ProtoError> {
        validate_limits(limits)?;
        use fields::c_authentication_poll_auth_session_status_response as f;
        let mut output = Vec::new();
        if let Some(value) = self.new_client_id {
            push_u64(&mut output, f::NEW_CLIENT_ID, value, limits)?;
        }
        if let Some(value) = &self.new_challenge_url {
            push_string(&mut output, f::NEW_CHALLENGE_URL, value, limits)?;
        }
        if let Some(value) = &self.refresh_token {
            push_string(&mut output, f::REFRESH_TOKEN, value.expose_secret(), limits)?;
        }
        if let Some(value) = &self.access_token {
            push_string(&mut output, f::ACCESS_TOKEN, value.expose_secret(), limits)?;
        }
        if let Some(value) = self.had_remote_interaction {
            push_bool(&mut output, f::HAD_REMOTE_INTERACTION, value, limits)?;
        }
        if let Some(value) = &self.account_name {
            push_string(&mut output, f::ACCOUNT_NAME, value, limits)?;
        }
        if let Some(value) = &self.new_guard_data {
            push_string(
                &mut output,
                f::NEW_GUARD_DATA,
                value.expose_secret(),
                limits,
            )?;
        }
        if let Some(value) = &self.agreement_session_url {
            push_string(&mut output, f::AGREEMENT_SESSION_URL, value, limits)?;
        }
        Ok(output)
    }
    fn decode(input: &[u8], limits: ProtoLimits) -> Result<Self, ProtoError> {
        let mut reader = Reader::new(input, limits)?;
        let mut output = Self::default();
        use fields::c_authentication_poll_auth_session_status_response as f;
        while let Some(field) = reader.next()? {
            match field.number {
                f::NEW_CLIENT_ID => output.new_client_id = Some(read_u64(field)?),
                f::NEW_CHALLENGE_URL => output.new_challenge_url = Some(read_string(field)?),
                f::REFRESH_TOKEN => {
                    output.refresh_token = Some(SecretString::new(read_string(field)?))
                }
                f::ACCESS_TOKEN => {
                    output.access_token = Some(SecretString::new(read_string(field)?))
                }
                f::HAD_REMOTE_INTERACTION => {
                    output.had_remote_interaction = Some(read_bool(field)?)
                }
                f::ACCOUNT_NAME => output.account_name = Some(read_string(field)?),
                f::NEW_GUARD_DATA => {
                    output.new_guard_data = Some(SecretString::new(read_string(field)?))
                }
                f::AGREEMENT_SESSION_URL => {
                    output.agreement_session_url = Some(read_string(field)?)
                }
                _ => {}
            }
        }
        Ok(output)
    }
}

/// Encodes a Steam password using the PKCS#1 v1.5 RSA operation required by the auth service.
/// The result is base64-encoded as expected by `BeginAuthSessionViaCredentials`.
pub fn encrypt_password(
    modulus_hex: &str,
    exponent_hex: &str,
    password: &str,
) -> Result<SecretString, PasswordEncryptionError> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use rand::rng;
    use rsa::{BoxedUint, Pkcs1v15Encrypt, RsaPublicKey};

    if modulus_hex.len() > 2048 || exponent_hex.len() > 32 || password.len() > 1024 {
        return Err(PasswordEncryptionError::InvalidKey);
    }
    let modulus = decode_hex(modulus_hex).ok_or(PasswordEncryptionError::InvalidKey)?;
    let exponent = decode_hex(exponent_hex).ok_or(PasswordEncryptionError::InvalidKey)?;
    if modulus.len() < 128 || exponent.is_empty() {
        return Err(PasswordEncryptionError::InvalidKey);
    }
    let n = BoxedUint::from_be_slice_vartime(&modulus);
    let e = BoxedUint::from_be_slice_vartime(&exponent);
    let key = RsaPublicKey::new(n, e).map_err(|_| PasswordEncryptionError::InvalidKey)?;
    let mut random = rng();
    let encrypted = key
        .encrypt(&mut random, Pkcs1v15Encrypt, password.as_bytes())
        .map_err(|_| PasswordEncryptionError::EncryptionFailed)?;
    Ok(SecretString::new(STANDARD.encode(encrypted)))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PasswordEncryptionError {
    InvalidKey,
    EncryptionFailed,
}

impl fmt::Display for PasswordEncryptionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidKey => "authentication RSA key is invalid",
            Self::EncryptionFailed => "authentication password encryption failed",
        })
    }
}

impl std::error::Error for PasswordEncryptionError {}

fn decode_hex(input: &str) -> Option<Vec<u8>> {
    if input.is_empty() || input.len() % 2 != 0 {
        return None;
    }
    let mut output = Vec::with_capacity(input.len() / 2);
    let bytes = input.as_bytes();
    for pair in bytes.chunks_exact(2) {
        let high = hex_nibble(pair[0])?;
        let low = hex_nibble(pair[1])?;
        output.push((high << 4) | low);
    }
    Some(output)
}

fn hex_nibble(value: u8) -> Option<u8> {
    match value.to_ascii_lowercase() {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> ProtoLimits {
        ProtoLimits {
            max_message_bytes: 4096,
            max_field_bytes: 1024,
            max_fields: 64,
            max_repeated_items: 8,
            max_multi_messages: 4,
        }
    }

    #[test]
    fn credential_auth_messages_round_trip_and_redact_secrets() {
        let request = BeginAuthSessionViaCredentialsRequest {
            account_name: Some("account".into()),
            encrypted_password: Some(SecretString::new("encrypted")),
            encryption_timestamp: Some(123),
            platform_type: Some(AuthTokenPlatformType::SteamClient as i32),
            persistence: Some(SessionPersistence::Persistent as i32),
            device_details: Some(AuthenticationDeviceDetails {
                device_friendly_name: Some("test".into()),
                platform_type: Some(AuthTokenPlatformType::SteamClient as i32),
                ..AuthenticationDeviceDetails::default()
            }),
            ..BeginAuthSessionViaCredentialsRequest::default()
        };
        let encoded = request.encode(limits()).unwrap();
        let decoded = BeginAuthSessionViaCredentialsRequest::decode(&encoded, limits()).unwrap();
        assert_eq!(decoded, request);
        assert!(!format!("{decoded:?}").contains("SecretString(\"encrypted\""));

        let response = PollAuthSessionStatusResponse {
            refresh_token: Some(SecretString::new("refresh")),
            access_token: Some(SecretString::new("access")),
            new_guard_data: Some(SecretString::new("guard")),
            ..PollAuthSessionStatusResponse::default()
        };
        let debug = format!("{response:?}");
        assert!(!debug.contains("SecretString(\"refresh"));
        assert!(!debug.contains("SecretString(\"access"));
        assert!(!debug.contains("SecretString(\"guard"));
    }

    #[test]
    fn rsa_password_encryption_rejects_bad_keys() {
        assert_eq!(
            encrypt_password("00", "010001", "secret"),
            Err(PasswordEncryptionError::InvalidKey)
        );
        assert_eq!(
            encrypt_password("zz", "010001", "secret"),
            Err(PasswordEncryptionError::InvalidKey)
        );
    }
}
