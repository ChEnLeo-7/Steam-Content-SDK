//! Depot-key decryption of the filenames a Manifest carries.
//!
//! A Manifest does not encrypt its own body; it encrypts each file's name and each content chunk with
//! the Depot key. This module implements the name half, matching the behaviour of the pinned reference
//! (`DepotManifest.DecryptFilenames` at SteamKit2 `9c7f3c3fab6a8cf4ddd6cc7fe11bee70154e82d4`):
//!
//! 1. the stored name is Base64, decoded first;
//! 2. AES-256 with the 32-byte Depot key, block size 128;
//! 3. the first block is decrypted in ECB mode with no padding, and that result is the IV;
//! 4. the remainder is decrypted in CBC mode with PKCS#7 padding using that IV;
//! 5. one trailing NUL byte is dropped, and the alternate directory separator is normalised to `/`.
//!
//! The implementation is independent: it was written from the observed format facts above rather than
//! translated, and its tests build their own ciphertext with the same primitives in reverse.

use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use aes::{Aes256, Block};
use std::fmt;

/// The AES block size, and therefore the length of the IV prefix.
const BLOCK: usize = 16;

/// Removes PKCS#7 padding, returning the unpadded prefix.
///
/// The padding is validated rather than assumed: the final byte must describe a length between one and
/// one block, and every byte it covers must carry that same value.
fn pkcs7_unpad(padded: &[u8]) -> Result<&[u8], FilenameDecryptError> {
    let last = *padded.last().ok_or(FilenameDecryptError::InvalidPadding)?;
    let padding = usize::from(last);
    if padding == 0 || padding > BLOCK || padding > padded.len() {
        return Err(FilenameDecryptError::InvalidPadding);
    }
    let boundary = padded.len() - padding;
    if padded[boundary..].iter().any(|byte| *byte != last) {
        return Err(FilenameDecryptError::InvalidPadding);
    }
    Ok(&padded[..boundary])
}

/// Appends PKCS#7 padding, for the synthetic fixtures only.
fn pkcs7_pad(buffer: &mut Vec<u8>) {
    let padding = BLOCK - (buffer.len() % BLOCK);
    buffer.extend(std::iter::repeat_n(
        u8::try_from(padding).unwrap_or(1),
        padding,
    ));
}
/// The largest encrypted name accepted before decoding.
pub const MAX_ENCRYPTED_NAME_BYTES: usize = 4096;
/// The largest decoded name accepted.
pub const MAX_DECRYPTED_NAME_BYTES: usize = 4096;

/// A typed rejection of an encrypted filename.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FilenameDecryptError {
    /// The key was not the 32 bytes AES-256 requires.
    InvalidKeyLength,
    /// The ciphertext was shorter than an IV prefix plus one block.
    TooShort,
    /// The ciphertext was not a whole number of blocks.
    NotBlockAligned,
    /// The ciphertext exceeded [`MAX_ENCRYPTED_NAME_BYTES`].
    TooLong,
    /// The padding did not describe a valid plaintext length.
    InvalidPadding,
    /// The plaintext was not valid UTF-8.
    InvalidUtf8,
    /// The decoded name exceeded [`MAX_DECRYPTED_NAME_BYTES`].
    DecodedTooLong,
    /// The stored name was not valid Base64, described by its shape rather than its bytes.
    InvalidBase64(StoredNameShape),
}

/// The shape of one stored name: its length and character-class counts.
///
/// A name that fails to decode can be described by this without printing it, which is what a live
/// diagnostic needs. Nothing of the name itself is retained.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StoredNameShape {
    /// Length in bytes.
    pub length: usize,
    /// Letters and digits.
    pub alnum: u32,
    /// `+` or `/`, the standard alphabet's two non-alphanumeric characters.
    pub plus_or_slash: u32,
    /// `-` or `_`, the URL-safe alphabet's two.
    pub minus_or_underscore: u32,
    /// `=` padding characters.
    pub padding: u32,
    /// ASCII whitespace, which the reference's decoder ignores.
    pub whitespace: u32,
    /// NUL bytes, which no stored name should carry.
    pub nul: u32,
    /// Anything else, which no Base64 alphabet uses and no decoder ignores.
    pub other: u32,
    /// Whether the last byte is NUL.
    pub trailing_nul: bool,
    /// Length modulo four, which padding must complete.
    pub length_mod_four: u8,
}

/// Classifies one stored name.
pub fn stored_name_shape(value: &str) -> StoredNameShape {
    let mut shape = StoredNameShape {
        length: value.len(),
        length_mod_four: u8::try_from(value.len() % 4).unwrap_or(0),
        trailing_nul: value.ends_with('\0'),
        ..StoredNameShape::default()
    };
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' => shape.alnum = shape.alnum.saturating_add(1),
            b'+' | b'/' => shape.plus_or_slash = shape.plus_or_slash.saturating_add(1),
            b'-' | b'_' => shape.minus_or_underscore = shape.minus_or_underscore.saturating_add(1),
            b'=' => shape.padding = shape.padding.saturating_add(1),
            byte if byte.is_ascii_whitespace() => {
                shape.whitespace = shape.whitespace.saturating_add(1);
            }
            0 => shape.nul = shape.nul.saturating_add(1),
            _ => shape.other = shape.other.saturating_add(1),
        }
    }
    shape
}

impl fmt::Display for FilenameDecryptError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::InvalidKeyLength => "manifest filename key is not 32 bytes",
            Self::TooShort => {
                "encrypted manifest filename is shorter than one IV prefix plus a block"
            }
            Self::NotBlockAligned => "encrypted manifest filename is not block aligned",
            Self::TooLong => "encrypted manifest filename exceeds the accepted length",
            Self::InvalidPadding => "manifest filename padding is invalid",
            Self::InvalidUtf8 => "decrypted manifest filename is not valid UTF-8",
            Self::DecodedTooLong => "decrypted manifest filename exceeds the accepted length",
            Self::InvalidBase64(_) => "stored manifest filename is not valid Base64",
        };
        formatter.write_str(text)
    }
}

/// Decrypts one Manifest filename with the Depot key.
///
/// The input is the raw Base64-decoded ciphertext, so this never depends on a Base64 codec. The result
/// is UTF-8 with one trailing NUL dropped and `\` normalised to `/`; callers still apply their own
/// portable-path rules before using it.
pub fn decrypt_manifest_filename(
    encrypted: &[u8],
    key: &[u8],
) -> Result<String, FilenameDecryptError> {
    if key.len() != 32 {
        return Err(FilenameDecryptError::InvalidKeyLength);
    }
    if encrypted.len() > MAX_ENCRYPTED_NAME_BYTES {
        return Err(FilenameDecryptError::TooLong);
    }
    if encrypted.len() < BLOCK * 2 {
        return Err(FilenameDecryptError::TooShort);
    }
    if encrypted.len() % BLOCK != 0 {
        return Err(FilenameDecryptError::NotBlockAligned);
    }
    let mut plaintext = decrypt_iv_prefixed_cbc(encrypted, key)?;
    if plaintext.last() == Some(&0) {
        plaintext.pop();
    }
    if plaintext.len() > MAX_DECRYPTED_NAME_BYTES {
        return Err(FilenameDecryptError::DecodedTooLong);
    }
    let text = String::from_utf8(plaintext).map_err(|_| FilenameDecryptError::InvalidUtf8)?;
    Ok(text.replace('\\', "/"))
}

/// The shared envelope: an ECB-decrypted IV prefix followed by CBC/PKCS7.
fn decrypt_iv_prefixed_cbc(encrypted: &[u8], key: &[u8]) -> Result<Vec<u8>, FilenameDecryptError> {
    let cipher = Aes256::new_from_slice(key).map_err(|_| FilenameDecryptError::InvalidKeyLength)?;
    let mut iv: [u8; BLOCK] = encrypted[..BLOCK]
        .try_into()
        .map_err(|_| FilenameDecryptError::TooShort)?;
    let mut iv_block = Block::clone_from_slice(&iv);
    cipher.decrypt_block(&mut iv_block);
    iv.copy_from_slice(&iv_block);
    let mut buffer = encrypted[BLOCK..].to_vec();
    let mut previous = iv;
    for chunk in buffer.chunks_exact_mut(BLOCK) {
        let mut block = Block::clone_from_slice(chunk);
        cipher.decrypt_block(&mut block);
        for (index, byte) in block.iter_mut().enumerate() {
            *byte ^= previous[index];
        }
        previous.copy_from_slice(chunk);
        chunk.copy_from_slice(&block);
    }
    Ok(pkcs7_unpad(&buffer)?.to_vec())
}

/// Decrypts the names a decoded Manifest payload still holds encrypted.
///
/// The decode layer refuses a manifest whose metadata declares encrypted names, because every name must
/// pass the validated path constructor. Decrypting here - on the decoded wire payload, before that
/// constructor runs - keeps exactly one validated constructor in the model and matches the reference
/// order of operations (parse the manifest, then decrypt its names). It returns how many names it
/// decrypted.
pub fn decrypt_payload_filenames(
    payload: &mut crate::WireContentManifestPayload,
    key: &[u8],
) -> Result<u32, FilenameDecryptError> {
    let mut decrypted = 0_u32;
    for mapping in &mut payload.mappings {
        if let Some(name) = mapping.filename.as_deref() {
            let raw = decode_base64(name)?;
            mapping.filename = Some(decrypt_manifest_filename(&raw, key)?);
            decrypted = decrypted.saturating_add(1);
        }
        if let Some(link) = mapping.linktarget.as_deref() {
            let raw = decode_base64(link)?;
            mapping.linktarget = Some(decrypt_manifest_filename(&raw, key)?);
        }
    }
    Ok(decrypted)
}

/// Decodes one stored name, accepting the padded and unpadded alphabets Steam uses.
///
/// The reference decodes with `Convert.TryFromBase64Chars` and sizes its buffer as `length / 4 * 3`
/// precisely because padding may be present or absent, so a decoder that insists on padding would reject a
/// name the reference accepts.
fn decode_base64(value: &str) -> Result<Vec<u8>, FilenameDecryptError> {
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
    use base64::Engine;
    // The reference decodes with `Convert.TryFromBase64Chars`, which ignores whitespace, tolerates missing
    // padding and accepts the URL-safe alphabet; a live name carried two whitespace bytes between 103
    // alphanumerics and one padding character, which made every strict decoder refuse it.
    let cleaned: String = value
        .chars()
        .filter(|character| !character.is_ascii_whitespace() && *character != '\0')
        .collect();
    STANDARD
        .decode(&cleaned)
        .or_else(|_| STANDARD_NO_PAD.decode(cleaned.trim_end_matches('=')))
        .or_else(|_| URL_SAFE.decode(&cleaned))
        .or_else(|_| URL_SAFE_NO_PAD.decode(cleaned.trim_end_matches('=')))
        .map_err(|_| FilenameDecryptError::InvalidBase64(stored_name_shape(value)))
}

/// Builds the ciphertext this module decrypts, for tests and for synthetic fixtures.
///
/// Encrypting is the exact inverse: the first block is ECB of the IV, and the remainder is CBC of the
/// PKCS#7-padded plaintext under that same IV.
pub fn encrypt_manifest_filename_for_fixture(
    plaintext: &[u8],
    key: &[u8],
    iv: &[u8; BLOCK],
) -> Result<Vec<u8>, FilenameDecryptError> {
    if key.len() != 32 {
        return Err(FilenameDecryptError::InvalidKeyLength);
    }
    let cipher = Aes256::new_from_slice(key).map_err(|_| FilenameDecryptError::InvalidKeyLength)?;
    let mut prefix = Block::clone_from_slice(iv);
    cipher.encrypt_block(&mut prefix);

    let mut padded = plaintext.to_vec();
    pkcs7_pad(&mut padded);
    let mut previous = *iv;
    let mut body = padded;
    for chunk in body.chunks_exact_mut(BLOCK) {
        for (index, byte) in chunk.iter_mut().enumerate() {
            *byte ^= previous[index];
        }
        let mut block = Block::clone_from_slice(chunk);
        cipher.encrypt_block(&mut block);
        previous.copy_from_slice(&block);
        chunk.copy_from_slice(&block);
    }
    let mut out = prefix.to_vec();
    out.extend_from_slice(&body);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [0x5a; 32];
    const IV: [u8; BLOCK] = [0x11; BLOCK];

    #[test]
    fn decrypts_the_names_a_payload_still_holds_encrypted() {
        use base64::Engine;

        let name = b"materials/models/props_c17/oildrum001.mdl";
        let ciphertext = encrypt_manifest_filename_for_fixture(name, &KEY, &IV).unwrap();
        let encoded = base64::engine::general_purpose::STANDARD.encode(&ciphertext);
        let mut payload = sc_proto::ContentManifestPayload {
            mappings: vec![sc_proto::ManifestFile {
                filename: Some(encoded),
                ..sc_proto::ManifestFile::default()
            }],
        };
        assert_eq!(decrypt_payload_filenames(&mut payload, &KEY).unwrap(), 1);
        assert_eq!(
            payload.mappings[0].filename.as_deref(),
            Some("materials/models/props_c17/oildrum001.mdl")
        );
    }

    #[test]
    fn rejects_a_payload_name_that_is_not_base64() {
        let mut payload = sc_proto::ContentManifestPayload {
            mappings: vec![sc_proto::ManifestFile {
                filename: Some("not base64 ***".to_owned()),
                ..sc_proto::ManifestFile::default()
            }],
        };
        assert!(matches!(
            decrypt_payload_filenames(&mut payload, &KEY),
            Err(FilenameDecryptError::InvalidBase64(shape)) if shape.length == "not base64 ***".len()
        ));
    }

    #[test]
    fn decrypts_a_name_the_reference_scheme_encrypts() {
        let name = b"materials/models/props_c17/oildrum001.mdl";
        let encrypted = encrypt_manifest_filename_for_fixture(name, &KEY, &IV).unwrap();
        assert_eq!(
            decrypt_manifest_filename(&encrypted, &KEY).unwrap(),
            "materials/models/props_c17/oildrum001.mdl"
        );
    }

    #[test]
    fn drops_a_trailing_nul_and_normalises_the_separator() {
        let name = b"scripts\\game\\x.nut\0";
        let encrypted = encrypt_manifest_filename_for_fixture(name, &KEY, &IV).unwrap();
        assert_eq!(
            decrypt_manifest_filename(&encrypted, &KEY).unwrap(),
            "scripts/game/x.nut"
        );
    }

    #[test]
    fn rejects_a_short_or_misaligned_ciphertext() {
        assert_eq!(
            decrypt_manifest_filename(&[0_u8; 16], &KEY),
            Err(FilenameDecryptError::TooShort)
        );
        assert_eq!(
            decrypt_manifest_filename(&[0_u8; 40], &KEY),
            Err(FilenameDecryptError::NotBlockAligned)
        );
    }

    #[test]
    fn rejects_a_wrong_key_length() {
        assert_eq!(
            decrypt_manifest_filename(&[0_u8; 32], &[0_u8; 16]),
            Err(FilenameDecryptError::InvalidKeyLength)
        );
    }

    #[test]
    fn rejects_ciphertext_that_is_not_this_scheme() {
        // Two blocks of zeros decrypt to a plaintext whose padding must disagree with any block.
        assert!(matches!(
            decrypt_manifest_filename(&[0_u8; 32], &KEY),
            Err(FilenameDecryptError::InvalidPadding) | Err(FilenameDecryptError::InvalidUtf8)
        ));
    }
}
