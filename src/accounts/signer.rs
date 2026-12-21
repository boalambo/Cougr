use soroban_sdk::{Address, Bytes, Env};

use super::error::AccountError;
use super::intent::{IntentProofKind, IntentSigner, SignedIntent};
use super::secp256r1_auth::{verify_secp256r1, Secp256r1Storage};

/// Base signer verification interface for the account kernel.
pub trait AccountSigner {
    fn verify(
        &self,
        env: &Env,
        account: &Address,
        intent: &SignedIntent,
    ) -> Result<(), AccountError>;
}

/// Direct owner signer backed by Soroban `require_auth`.
pub struct DirectAuthSigner;

impl AccountSigner for DirectAuthSigner {
    fn verify(
        &self,
        _env: &Env,
        account: &Address,
        intent: &SignedIntent,
    ) -> Result<(), AccountError> {
        if intent.signer.kind != IntentSigner::Direct {
            return Err(AccountError::SignerMismatch);
        }
        account.require_auth();
        Ok(())
    }
}

/// Session signer used for explicit session intents.
pub struct SessionAuthSigner;

impl AccountSigner for SessionAuthSigner {
    fn verify(
        &self,
        _env: &Env,
        _account: &Address,
        intent: &SignedIntent,
    ) -> Result<(), AccountError> {
        if intent.signer.kind != IntentSigner::Session {
            return Err(AccountError::SignerMismatch);
        }
        Ok(())
    }
}

/// Passkey signer backed by stored secp256r1 keys.
pub struct Secp256r1PasskeySigner;

impl AccountSigner for Secp256r1PasskeySigner {
    fn verify(
        &self,
        env: &Env,
        account: &Address,
        intent: &SignedIntent,
    ) -> Result<(), AccountError> {
        if intent.signer.kind != IntentSigner::Passkey {
            return Err(AccountError::SignerMismatch);
        }
        let key = Secp256r1Storage::find_by_label(env, account, &intent.signer.label)
            .ok_or(AccountError::SignerNotRegistered)?;
        let message = match intent.proof.kind {
            IntentProofKind::Secp256r1 => intent.action_hash.to_bytes(),
            IntentProofKind::WebAuthn => {
                let auth = &intent.proof.authenticator_data;
                let client = &intent.proof.client_data_json;
                if auth.len() > 1024 || client.len() > 2048 {
                    return Err(AccountError::WebAuthnInputTooLarge);
                }
                if auth.len() < 37 {
                    return Err(AccountError::InvalidWebAuthnData);
                }
                if auth.get(32).unwrap_or(0) & 1 == 0 {
                    return Err(AccountError::UserPresenceRequired);
                }
                let json = client.to_alloc_vec();
                let json =
                    core::str::from_utf8(&json).map_err(|_| AccountError::InvalidWebAuthnData)?;
                let (kind, challenge) = parse_client_data(json)?;
                if kind != "webauthn.get" {
                    return Err(AccountError::WebAuthnTypeMismatch);
                }
                if challenge != base64url(&intent.action_hash.to_array()) {
                    return Err(AccountError::WebAuthnChallengeMismatch);
                }
                let digest = env.crypto().sha256(client);
                let mut message = auth.clone();
                message.append(&Bytes::from_array(env, &digest.to_array()));
                message
            }
            _ => return Err(AccountError::InvalidSignature),
        };
        verify_secp256r1(env, &key.public_key, &message, &intent.proof.signature)
    }
}

fn parse_client_data(json: &str) -> Result<(&str, &str), AccountError> {
    let bytes = json.as_bytes();
    let mut type_value = None;
    let mut challenge_value = None;
    let mut i = 0;
    // Client data is a flat JSON object. Only inspect its direct string members;
    // skip nested values and quoted text so nested keys cannot shadow protocol fields.
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i) != Some(&b'{') {
        return Err(AccountError::InvalidWebAuthnData);
    }
    i += 1;
    loop {
        skip_ws(bytes, &mut i);
        if bytes.get(i) == Some(&b'}') {
            i += 1;
            break;
        }
        let key = read_json_string(json, &mut i)?;
        skip_ws(bytes, &mut i);
        if bytes.get(i) != Some(&b':') {
            return Err(AccountError::InvalidWebAuthnData);
        }
        i += 1;
        skip_ws(bytes, &mut i);
        let capture = key == "type" || key == "challenge";
        let value = if bytes.get(i) == Some(&b'"') {
            Some(read_json_string(json, &mut i)?)
        } else {
            skip_json_value(bytes, &mut i)?;
            None
        };
        if capture {
            let value = value.ok_or(AccountError::InvalidWebAuthnData)?;
            if key == "type" {
                if type_value.replace(value).is_some() {
                    return Err(AccountError::InvalidWebAuthnData);
                }
            } else if challenge_value.replace(value).is_some() {
                return Err(AccountError::InvalidWebAuthnData);
            }
        }
        skip_ws(bytes, &mut i);
        match bytes.get(i) {
            Some(b',') => i += 1,
            Some(b'}') => {
                i += 1;
                break;
            }
            _ => return Err(AccountError::InvalidWebAuthnData),
        }
    }
    skip_ws(bytes, &mut i);
    if i != bytes.len() {
        return Err(AccountError::InvalidWebAuthnData);
    }
    Ok((
        type_value.ok_or(AccountError::InvalidWebAuthnData)?,
        challenge_value.ok_or(AccountError::InvalidWebAuthnData)?,
    ))
}

fn skip_ws(bytes: &[u8], i: &mut usize) {
    while *i < bytes.len() && bytes[*i].is_ascii_whitespace() {
        *i += 1;
    }
}

fn read_json_string<'a>(json: &'a str, i: &mut usize) -> Result<&'a str, AccountError> {
    let bytes = json.as_bytes();
    if bytes.get(*i) != Some(&b'"') {
        return Err(AccountError::InvalidWebAuthnData);
    }
    *i += 1;
    let start = *i;
    while *i < bytes.len() {
        match bytes[*i] {
            b'"' => {
                let value = &json[start..*i];
                *i += 1;
                return Ok(value);
            }
            b'\\' => return Err(AccountError::InvalidWebAuthnData),
            byte if byte < 0x20 => return Err(AccountError::InvalidWebAuthnData),
            _ => *i += 1,
        }
    }
    Err(AccountError::InvalidWebAuthnData)
}

fn skip_json_value(bytes: &[u8], i: &mut usize) -> Result<(), AccountError> {
    let start = *i;
    let mut depth = 0u32;
    let mut quoted = false;
    while *i < bytes.len() {
        let byte = bytes[*i];
        if quoted {
            if byte == b'\\' {
                *i += 2;
                continue;
            }
            if byte == b'"' {
                quoted = false;
            }
        } else {
            match byte {
                b'"' => quoted = true,
                b'{' | b'[' => depth += 1,
                b'}' | b']' if depth > 0 => depth -= 1,
                b',' | b'}' if depth == 0 => break,
                _ => {}
            }
        }
        *i += 1;
    }
    if *i == start || quoted {
        return Err(AccountError::InvalidWebAuthnData);
    }
    Ok(())
}

fn base64url(input: &[u8]) -> alloc::string::String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut output = alloc::string::String::new();
    let (chunks, rest) = input.as_chunks::<3>();
    for chunk in chunks {
        output.push(ALPHABET[(chunk[0] >> 2) as usize] as char);
        output.push(ALPHABET[(((chunk[0] & 3) << 4) | (chunk[1] >> 4)) as usize] as char);
        output.push(ALPHABET[(((chunk[1] & 15) << 2) | (chunk[2] >> 6)) as usize] as char);
        output.push(ALPHABET[(chunk[2] & 63) as usize] as char);
    }
    if rest.len() == 1 {
        output.push(ALPHABET[(rest[0] >> 2) as usize] as char);
        output.push(ALPHABET[((rest[0] & 3) << 4) as usize] as char);
    } else if rest.len() == 2 {
        output.push(ALPHABET[(rest[0] >> 2) as usize] as char);
        output.push(ALPHABET[(((rest[0] & 3) << 4) | (rest[1] >> 4)) as usize] as char);
        output.push(ALPHABET[((rest[1] & 15) << 2) as usize] as char);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_data_extracts_expected_members() {
        assert_eq!(
            parse_client_data(r#"{"type":"webauthn.get","challenge":"AQID"}"#),
            Ok(("webauthn.get", "AQID"))
        );
    }

    #[test]
    fn client_data_rejects_duplicate_and_escaped_members() {
        assert_eq!(
            parse_client_data(r#"{"type":"webauthn.get","type":"x","challenge":"AQID"}"#),
            Err(AccountError::InvalidWebAuthnData)
        );
        assert_eq!(
            parse_client_data(r#"{"type":"webauthn.get","challenge":"AQ\\u0049D"}"#),
            Err(AccountError::InvalidWebAuthnData)
        );
    }

    #[test]
    fn action_hash_encoding_is_unpadded_base64url() {
        assert_eq!(base64url(&[0, 1, 2]), "AAEC");
        assert_eq!(base64url(&[0xff, 0xff]), "__8");
    }
}
