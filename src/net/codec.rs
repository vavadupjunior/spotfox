//! Small encodings used by the protocol: base64, base62 (Spotify IDs) and
//! hexadecimal.

use anyhow::{Result, bail};

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Decodes standard or URL-safe base64, with or without padding.
pub fn base64_decode(text: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\r' | b'\n' | b' ' => continue,
            _ => bail!("invalid base64 character"),
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Ok(out)
}

pub fn hex_encode(data: &[u8]) -> String {
    const H: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(data.len() * 2);
    for b in data {
        s.push(H[(b >> 4) as usize] as char);
        s.push(H[(b & 15) as usize] as char);
    }
    s
}

pub fn hex_decode(text: &str) -> Result<Vec<u8>> {
    let t = text.as_bytes();
    if t.len() % 2 != 0 {
        bail!("odd-length hex string");
    }
    let nib = |c: u8| -> Result<u8> {
        Ok(match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            b'A'..=b'F' => c - b'A' + 10,
            _ => bail!("invalid hex character"),
        })
    };
    t.chunks(2).map(|p| Ok((nib(p[0])? << 4) | nib(p[1])?)).collect()
}

const B62: &[u8; 62] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

/// Base62 ID (22 characters) -> 16-byte GID.
pub fn base62_to_gid(id: &str) -> Result<[u8; 16]> {
    let mut n: u128 = 0;
    for c in id.bytes() {
        let Some(d) = B62.iter().position(|&x| x == c) else {
            bail!("invalid Spotify ID: {id}")
        };
        n = n
            .checked_mul(62)
            .and_then(|v| v.checked_add(d as u128))
            .ok_or_else(|| anyhow::anyhow!("ID too long"))?;
    }
    Ok(n.to_be_bytes())
}

/// 16-byte GID -> base62 ID (22 characters).
pub fn gid_to_base62(gid: &[u8]) -> String {
    let mut n = gid.iter().fold(0u128, |acc, &b| (acc << 8) | b as u128);
    let mut out = [b'0'; 22];
    for slot in out.iter_mut().rev() {
        *slot = B62[(n % 62) as usize];
        n /= 62;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b64() {
        for s in ["", "f", "fo", "foo", "foob", "fooba", "foobar"] {
            assert_eq!(base64_decode(&base64_encode(s.as_bytes())).unwrap(), s.as_bytes());
        }
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn b62() {
        let id = "4uLU6hMCjMI75M1A2tKUQC";
        let gid = base62_to_gid(id).unwrap();
        assert_eq!(gid_to_base62(&gid), id);
        assert_eq!(hex_encode(&gid).len(), 32);
        assert_eq!(hex_decode(&hex_encode(&gid)).unwrap(), gid);
    }
}
