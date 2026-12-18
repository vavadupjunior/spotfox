//! Audio key derivation and CDN decryption: thin public wrappers over the
//! `native` module (key transform, KDF and AES-128-CTR).
use anyhow::{Result, ensure};

pub use super::native::cipher::AES_IV;

pub fn derive_audio_key(obfuscated_key: &[u8; 16], metadata: &[u8; 4]) -> Result<[u8; 16]> {
    super::native::cipher::derive_audio_key(obfuscated_key, metadata)
}

pub fn decrypt_cdn(encrypted: &[u8], k_eff: &[u8; 16]) -> Result<Vec<u8>> {
    super::native::cipher::decrypt_cdn(encrypted, k_eff)
}

/// AES-128-CTR from offset 0, without skipping the 0xA7 header (FLAC streams).
pub fn decrypt_cdn_raw(encrypted: &[u8], k_eff: &[u8; 16]) -> Result<Vec<u8>> {
    ensure!(encrypted.len() > 4, "CDN file too short");
    let mut decrypted = encrypted.to_vec();
    super::native::aes_ctr::aes128_ctr_xor(k_eff, &AES_IV, &mut decrypted);
    Ok(decrypted)
}

pub fn decrypt_audio(encrypted: &[u8], obfuscated_key: &[u8; 16], metadata: &[u8; 4]) -> Result<Vec<u8>> {
    super::native::cipher::decrypt_audio(encrypted, obfuscated_key, metadata)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pure_transform_matches_reference_vector() {
        let key = [0u8; 16];
        let meta = [0u8; 4];
        let out28 = crate::stream::native::cipher::transform_out28(&key, &meta).unwrap();
        assert_eq!(
            hex::encode(out28),
            "814eaf441c1ba89e1bdf75d5f812b35f76a7d10776be77ba01000000"
        );
        assert_eq!(
            hex::encode(derive_audio_key(&key, &meta).unwrap()),
            "1be7ed2382e1701ab71713e34fa5df4a"
        );
    }
}
