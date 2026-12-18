//! Self-contained AES-128 (FIPS 197) in CTR mode (NIST SP 800-38A) with a
//! full 128-bit big-endian counter.

/// Fixed IV used for Spotify CDN AES-128-CTR streams.
pub const AES_IV: [u8; 16] = [
    0x72, 0xe0, 0x67, 0xfb, 0xdd, 0xcb, 0xcf, 0x77,
    0xeb, 0xe8, 0xbc, 0x64, 0x3f, 0x63, 0x0d, 0x93,
];

/// AES forward S-box.
const SBOX: [u8; 256] = [
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
    0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
    0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
    0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
    0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
    0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
    0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
    0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
    0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
    0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
    0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
    0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
    0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
    0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
    0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
    0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
];

/// Round constants for AES-128 key expansion.
const RCON: [u8; 10] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36];

/// Apply the S-box to each of the four bytes of a word.
fn sub_word(word: u32) -> u32 {
    let bytes = word.to_be_bytes();
    u32::from_be_bytes([
        SBOX[bytes[0] as usize],
        SBOX[bytes[1] as usize],
        SBOX[bytes[2] as usize],
        SBOX[bytes[3] as usize],
    ])
}

/// Expand a 16-byte AES-128 key into 44 big-endian 32-bit words.
fn expand_key(key: &[u8; 16]) -> [u32; 44] {
    let mut words = [0u32; 44];

    for (i, chunk) in key.chunks_exact(4).enumerate() {
        words[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }

    for i in 4..44 {
        let mut temp = words[i - 1];
        if i % 4 == 0 {
            temp = sub_word(temp.rotate_left(8));
            temp ^= (RCON[(i / 4) - 1] as u32) << 24;
        }
        words[i] = words[i - 4] ^ temp;
    }

    words
}

/// XOR a round key (four 32-bit words) into the column-major state.
fn add_round_key(state: &mut [u8; 16], round_key: &[u32]) {
    for (column, word) in round_key.iter().enumerate() {
        let key_bytes = word.to_be_bytes();
        let offset = column * 4;
        for row in 0..4 {
            state[offset + row] ^= key_bytes[row];
        }
    }
}

fn sub_bytes(state: &mut [u8; 16]) {
    for byte in state.iter_mut() {
        *byte = SBOX[*byte as usize];
    }
}

/// Cyclically shift each state row to the left by its row index.
fn shift_rows(state: &mut [u8; 16]) {
    let original = *state;
    for row in 0..4 {
        for column in 0..4 {
            let source_column = (column + row) % 4;
            state[row + 4 * column] = original[row + 4 * source_column];
        }
    }
}

/// Multiply by 2 in GF(2^8) modulo x^8 + x^4 + x^3 + x + 1.
fn xtime(value: u8) -> u8 {
    let shifted = value.wrapping_shl(1);
    if value & 0x80 != 0 {
        shifted ^ 0x1b
    } else {
        shifted
    }
}

/// Mix each column of the state with the AES MDS matrix.
fn mix_columns(state: &mut [u8; 16]) {
    for column in 0..4 {
        let offset = column * 4;
        let a0 = state[offset];
        let a1 = state[offset + 1];
        let a2 = state[offset + 2];
        let a3 = state[offset + 3];

        let t = a0 ^ a1 ^ a2 ^ a3;
        state[offset] = a0 ^ t ^ xtime(a0 ^ a1);
        state[offset + 1] = a1 ^ t ^ xtime(a1 ^ a2);
        state[offset + 2] = a2 ^ t ^ xtime(a2 ^ a3);
        state[offset + 3] = a3 ^ t ^ xtime(a3 ^ a0);
    }
}

/// Encrypt one 16-byte block with AES-128.
fn encrypt_block(round_keys: &[u32; 44], input: &[u8; 16]) -> [u8; 16] {
    let mut state = *input;
    add_round_key(&mut state, &round_keys[0..4]);

    for round in 1..10 {
        sub_bytes(&mut state);
        shift_rows(&mut state);
        mix_columns(&mut state);
        let offset = round * 4;
        add_round_key(&mut state, &round_keys[offset..offset + 4]);
    }

    sub_bytes(&mut state);
    shift_rows(&mut state);
    add_round_key(&mut state, &round_keys[40..44]);
    state
}

/// Increment a 128-bit big-endian counter, wrapping from all-ones to zero.
fn increment_counter(counter: &mut [u8; 16]) {
    for byte in counter.iter_mut().rev() {
        *byte = byte.wrapping_add(1);
        if *byte != 0 {
            break;
        }
    }
}

/// Encrypts or decrypts `data` in place with AES-128-CTR. The counter starts
/// at `iv` and is incremented as a big-endian u128 per block; the last block
/// may be partial.
pub fn aes128_ctr_xor(key: &[u8; 16], iv: &[u8; 16], data: &mut [u8]) {
    let round_keys = expand_key(key);
    let mut counter = *iv;

    for chunk in data.chunks_mut(16) {
        let keystream = encrypt_block(&round_keys, &counter);
        for (byte, mask) in chunk.iter_mut().zip(keystream.iter()) {
            *byte ^= *mask;
        }
        increment_counter(&mut counter);
    }
}

/// Encrypt or decrypt `data` in place using the fixed CDN IV.
pub fn decrypt_cdn(key: &[u8; 16], data: &mut [u8]) {
    aes128_ctr_xor(key, &AES_IV, data);
}
