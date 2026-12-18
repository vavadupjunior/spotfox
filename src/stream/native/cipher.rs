//! Audio key derivation and CDN decryption:
//! obfuscated key (16 B) -> transform (phase A + plain + bind) -> `out28` (28 B)
//! -> KDF mode 1 -> AES-128 key -> AES-128-CTR with the fixed IV, 0xA7 header skipped.

use anyhow::{ensure, Result};

use super::mem::{Mem, ANCHOR_BASE, SCRATCH_BASE};
use super::transform_plain::{transform_plain_exec, PhaseAState};
use super::vtable_gen::{SBOX, VTABLE_TARGETS, VBTABLE};

pub use super::aes_ctr::AES_IV;

/// Size of the unencrypted Spotify header prepended to CDN payloads.
pub const CDN_HEADER_LEN: usize = 0xA7;

/// Fixed 16-byte init string fed to the transform alongside the phase A output.
const INIT_STRING: [u8; 16] = [
    0xf0, 0xfc, 0x88, 0x02, 0x80, 0x01, 0xe7, 0x41,
    0x27, 0x2f, 0x2b, 0x7b, 0x16, 0x6c, 0x75, 0x2a,
];

/// Convert the 28-byte transform output into the effective AES-128 key.
pub fn effective_key_from_out28(out28: &[u8; 28]) -> [u8; 16] {
    super::kdf_gen::kdf_mode1(out28)
}

/// Runs the full key transform. `metadata` is unused: it doesn't affect the
/// transform or the KDF.
pub fn transform_out28(obfuscated_key: &[u8; 16], _metadata: &[u8; 4]) -> Result<[u8; 28]> {
    let mut mem = Mem::new(&SBOX, &VBTABLE, &VTABLE_TARGETS);
    let words = {
        let mut dispatch = |sel: u32, state: [u32; 4]| -> u32 {
            let a = SCRATCH_BASE;
            for (i, v) in state.iter().enumerate() {
                mem.st32(a + 4 * i as u64, *v);
            }
            unsafe {
                super::vtable_gen::f_4e6ac4(
                    &mut mem as *mut Mem,
                    ANCHOR_BASE + 0x28,
                    sel as u64,
                    a,
                ) as u32
            }
        };
        super::phase_a_gen::phase_a_generic(*obfuscated_key, &mut dispatch).as_array()
    };
    let input = PhaseAState::new(words, INIT_STRING);
    let out_addr = SCRATCH_BASE + 0x100;
    let res = unsafe { transform_plain_exec(&mut mem as *mut Mem, &input, out_addr) }
        .map_err(|e| anyhow::anyhow!("transform_plain failed: {e:?}"))?;
    Ok(res.out28)
}

/// Derives the AES-128 audio key from the obfuscated key of the key response.
pub fn derive_audio_key(obfuscated_key: &[u8; 16], metadata: &[u8; 4]) -> Result<[u8; 16]> {
    let out28 = transform_out28(obfuscated_key, metadata)?;
    Ok(effective_key_from_out28(&out28))
}

pub fn decrypt_audio_from_out28(encrypted: &[u8], out28: &[u8; 28]) -> Result<Vec<u8>> {
    let k_eff = effective_key_from_out28(out28);
    decrypt_cdn(encrypted, &k_eff)
}

/// Decrypt a CDN payload and return the raw Ogg stream after the 0xA7 header.
pub fn decrypt_cdn(encrypted: &[u8], k_eff: &[u8; 16]) -> Result<Vec<u8>> {
    ensure!(encrypted.len() > CDN_HEADER_LEN, "CDN file too short");
    let mut decrypted = encrypted.to_vec();
    super::aes_ctr::aes128_ctr_xor(k_eff, &AES_IV, &mut decrypted);
    Ok(decrypted[CDN_HEADER_LEN..].to_vec())
}

/// Full pipeline: obfuscated key + encrypted CDN payload -> Ogg Vorbis bytes.
pub fn decrypt_audio(
    encrypted: &[u8],
    obfuscated_key: &[u8; 16],
    metadata: &[u8; 4],
) -> Result<Vec<u8>> {
    let k_eff = derive_audio_key(obfuscated_key, metadata)?;
    decrypt_cdn(encrypted, &k_eff)
}
