//! Native Access Point (AP) protocol: TCP connection, DH handshake, Shannon,
//! and authentication to obtain reusable login5 credentials.

use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use hmac::{Hmac, Mac};
use num_bigint::BigUint;
use num_integer::Integer;
use num_traits::{One, Zero};
use sha1::Sha1;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::net::pb::{Msg, Writer};

type HmacSha1 = Hmac<Sha1>;

const AP_DEFAULT: &str = "ap-gew4.spotify.com:4070";
/// Access points tried in turn: port 4070 is often blocked on corporate,
/// school or hotel networks, while 443 and 80 go through.
pub const AP_FALLBACKS: [&str; 3] = [AP_DEFAULT, "ap.spotify.com:443", "ap.spotify.com:80"];

const DH_PRIME: &[u8] = &[
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xc9, 0x0f, 0xda, 0xa2, 0x21, 0x68, 0xc2, 0x34, 0xc4, 0xc6, 0x62,
    0x8b, 0x80, 0xdc, 0x1c, 0xd1, 0x29, 0x02, 0x4e, 0x08, 0x8a, 0x67, 0xcc, 0x74, 0x02, 0x0b, 0xbe, 0xa6, 0x3b, 0x13,
    0x9b, 0x22, 0x51, 0x4a, 0x08, 0x79, 0x8e, 0x34, 0x04, 0xdd, 0xef, 0x95, 0x19, 0xb3, 0xcd, 0x3a, 0x43, 0x1b, 0x30,
    0x2b, 0x0a, 0x6d, 0xf2, 0x5f, 0x14, 0x37, 0x4f, 0xe1, 0x35, 0x6d, 0x6d, 0x51, 0xc2, 0x45, 0xe4, 0x85, 0xb5, 0x76,
    0x62, 0x5e, 0x7e, 0xc6, 0xf4, 0x4c, 0x42, 0xe9, 0xa6, 0x3a, 0x36, 0x20, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff,
];

const DH_GENERATOR: u32 = 2;

// DH Key Exchange

fn powm(base: &BigUint, exp: &BigUint, modulus: &BigUint) -> BigUint {
    let mut base = base.clone();
    let mut exp = exp.clone();
    let mut result: BigUint = One::one();
    while !exp.is_zero() {
        if exp.is_odd() {
            result = (&result * &base) % modulus;
        }
        exp >>= 1;
        base = (&base * &base) % modulus;
    }
    result
}

struct DhKeys {
    private_key: BigUint,
    public_key: Vec<u8>,
}

impl DhKeys {
    fn generate() -> Self {
        use rand::Rng;
        let mut rng = rand::rng();
        let mut bytes = [0u8; 95];
        rng.fill(&mut bytes[..]);
        let private_key = BigUint::from_bytes_le(&bytes);
        let prime = BigUint::from_bytes_be(DH_PRIME);
        let g = BigUint::from(DH_GENERATOR);
        let public_key = powm(&g, &private_key, &prime).to_bytes_be();
        log::debug!(
            "DH: pub_key {} bytes, priv_key {} bytes",
            public_key.len(),
            private_key.to_bytes_be().len()
        );
        Self {
            private_key,
            public_key,
        }
    }

    fn shared_secret(&self, remote_key: &[u8]) -> Vec<u8> {
        let prime = BigUint::from_bytes_be(DH_PRIME);
        let remote = BigUint::from_bytes_be(remote_key);
        powm(&remote, &self.private_key, &prime).to_bytes_be()
    }
}

// Shannon framing

struct ShannonCodec {
    send: shannon::Shannon,
    send_nonce: u32,
    recv: shannon::Shannon,
    recv_nonce: u32,
}

impl ShannonCodec {
    fn new(send_key: &[u8], recv_key: &[u8]) -> Self {
        Self {
            send: shannon::Shannon::new(send_key),
            send_nonce: 0,
            recv: shannon::Shannon::new(recv_key),
            recv_nonce: 0,
        }
    }

    fn encode_packet(&mut self, cmd: u8, payload: &[u8]) -> Vec<u8> {
        let mut buf = Vec::with_capacity(3 + payload.len() + 4);
        buf.push(cmd);
        buf.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        buf.extend_from_slice(payload);

        self.send.nonce_u32(self.send_nonce);
        self.send_nonce += 1;
        self.send.encrypt(&mut buf);

        let mut mac = [0u8; 4];
        self.send.finish(&mut mac);
        buf.extend_from_slice(&mac);
        buf
    }

    fn decode_header(&mut self, header: &mut [u8; 3]) -> (u8, usize) {
        self.recv.nonce_u32(self.recv_nonce);
        self.recv_nonce += 1;
        self.recv.decrypt(header);
        let cmd = header[0];
        let size = u16::from_be_bytes([header[1], header[2]]) as usize;
        (cmd, size)
    }

    fn decode_payload(&mut self, payload: &mut [u8], mac: &[u8; 4]) -> Result<()> {
        self.recv.decrypt(payload);
        let mut computed = [0u8; 4];
        self.recv.finish(&mut computed);
        ensure!(computed == *mac, "Shannon MAC mismatch");
        Ok(())
    }
}

// AP Connection

pub struct ApConnection {
    stream: TcpStream,
    codec: ShannonCodec,
}

/// Identity and reusable credentials returned by APWelcome.
pub struct ApCredentials {
    pub username: String,
    pub auth_type: u64,
    pub auth_data: Vec<u8>,
}

impl ApConnection {
    /// Full AP connection: TCP + DH handshake + Shannon.
    pub async fn connect(ap_host: &str) -> Result<Self> {
        let host = if ap_host.is_empty() { AP_DEFAULT } else { ap_host };
        log::info!("AP: connecting to {host}");

        let stream = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(host))
            .await
            .context("AP timeout")?
            .context("AP TCP")?;
        stream.set_nodelay(true).ok();

        let mut conn = Self {
            stream,
            codec: ShannonCodec::new(&[], &[]),
        };
        conn.handshake().await?;
        Ok(conn)
    }

    async fn handshake(&mut self) -> Result<()> {
        let dh = DhKeys::generate();
        let mut nonce = [0u8; 16];
        rand::Rng::fill(&mut rand::rng(), &mut nonce[..]);

        // ClientHello (keyexchange.proto field numbers)
        // BuildInfo { product=10, product_flags=20, platform=30, version=40 }
        let mut build_info = Writer::new();
        build_info.varint(10, 0); // PRODUCT_CLIENT
        build_info.varint(20, 0); // PRODUCT_FLAG_NONE
        build_info.varint(30, 16); // PLATFORM_WIN32_X86_64
        build_info.varint(40, 117300517); // version

        // LoginCryptoHelloUnion { diffie_hellman { gc=10, server_keys_known=20 } }
        let mut dh_msg = Writer::new();
        dh_msg.bytes(10, &dh.public_key);
        dh_msg.varint(20, 1); // server_keys_known

        let mut login_crypto = Writer::new();
        login_crypto.message(10, &dh_msg);

        // ClientHello { build_info=10, cryptosuites_supported=30,
        //   login_crypto_hello=50, client_nonce=60, padding=70 }
        let mut hello = Writer::new();
        hello.message(10, &build_info);
        hello.varint(30, 0); // CRYPTO_SUITE_SHANNON
        hello.message(50, &login_crypto);
        hello.bytes(60, &nonce);
        hello.bytes(70, &[0x1e]); // padding

        let hello_bytes = hello.finish();
        let mut pkt = vec![0u8, 4]; // tag bytes
        pkt.extend_from_slice(&((2 + 4 + hello_bytes.len()) as u32).to_be_bytes());
        pkt.extend_from_slice(&hello_bytes);

        self.stream.write_all(&pkt).await.context("send ClientHello")?;
        let mut accumulator = pkt;

        let mut len_buf = [0u8; 4];
        self.stream
            .read_exact(&mut len_buf)
            .await
            .context("read AP response length")?;
        let resp_len = u32::from_be_bytes(len_buf) as usize;
        ensure!(
            resp_len >= 4 && resp_len < 1_000_000,
            "invalid AP response length: {resp_len}"
        );

        let mut resp_data = vec![0u8; resp_len - 4];
        self.stream
            .read_exact(&mut resp_data)
            .await
            .context("read AP response")?;

        accumulator.extend_from_slice(&len_buf);
        accumulator.extend_from_slice(&resp_data);

        let resp = Msg::new(&resp_data);
        // APResponseMessage { challenge=10 { login_crypto_challenge=10 { diffie_hellman=10 { gs=10, gs_signature=20 } } } }
        let challenge = resp.message(10);
        let lcc = challenge.message(10);
        let dh_resp = lcc.message(10);
        let remote_key = dh_resp.bytes(10);
        ensure!(!remote_key.is_empty(), "no DH key from server");
        log::debug!("AP: received server DH key ({} bytes)", remote_key.len());

        let shared_secret = dh.shared_secret(remote_key);
        log::trace!("AP: shared secret {} bytes", shared_secret.len());
        log::trace!("AP: accumulator {} bytes", accumulator.len());
        let (challenge_hmac, send_key, recv_key) = compute_keys(&shared_secret, &accumulator)?;
        log::trace!("AP: session keys derived");
        // ClientResponsePlaintext { login_crypto_response=10 { diffie_hellman=10 { hmac=10 } },
        //   pow_response=20 {}, crypto_response=30 {} }
        let mut dh_response = Writer::new();
        dh_response.bytes(10, &challenge_hmac);
        let mut login_resp = Writer::new();
        login_resp.message(10, &dh_response);
        let mut client_resp = Writer::new();
        client_resp.message(10, &login_resp);
        client_resp.message(20, &Writer::new()); // pow_response
        client_resp.message(30, &Writer::new()); // crypto_response

        let resp_bytes = client_resp.finish();
        let mut pkt = Vec::new();
        pkt.extend_from_slice(&((4 + resp_bytes.len()) as u32).to_be_bytes());
        pkt.extend_from_slice(&resp_bytes);
        self.stream.write_all(&pkt).await.context("send ClientResponse")?;

        self.codec = ShannonCodec::new(&send_key, &recv_key);
        log::info!("AP: handshake complete");
        Ok(())
    }

    /// Authenticates with an OAuth token (access_token).
    /// Returns the identity and reusable credentials (for login5).
    pub async fn authenticate_token(
        &mut self,
        username: &str,
        access_token: &str,
        device_id: &str,
    ) -> Result<ApCredentials> {
        self.authenticate_with(10, 3, username, access_token.as_bytes(), device_id)
            .await
    }

    async fn authenticate_with(
        &mut self,
        _cred_field: u32,
        auth_type: u64,
        username: &str,
        auth_data: &[u8],
        device_id: &str,
    ) -> Result<ApCredentials> {
        // ClientResponseEncrypted (authentication.proto):
        // login_credentials=0xa(10), system_info=0x32(50), version_string=0x46(70)
        // LoginCredentials: username=0xa(10), typ=0x14(20), auth_data=0x1e(30)
        // SystemInfo: cpu_family=0xa(10), os=0x3c(60), device_id=0x64(100)
        let mut cred_msg = Writer::new();
        cred_msg.string(10, username);
        cred_msg.varint(20, auth_type);
        cred_msg.bytes(30, auth_data);

        let mut sys_info = Writer::new();
        sys_info.varint(10, 2); // cpu_family = CPU_X86_64
        sys_info.varint(60, 1); // os = OS_WINDOWS
        sys_info.string(100, device_id);

        let mut login = Writer::new();
        login.message(10, &cred_msg);
        login.message(50, &sys_info);
        login.string(70, "spotfox-native");

        let login_data = login.finish();
        log::debug!("AP auth: sending {} bytes (cmd 0xab)", login_data.len());
        self.send_packet(0xab, &login_data).await?;

        let mut raw_header = [0u8; 3];
        match tokio::time::timeout(Duration::from_secs(5), self.stream.read_exact(&mut raw_header)).await {
            Ok(Ok(_)) => log::debug!("AP auth: received raw header: {}", hex::encode(&raw_header)),
            Ok(Err(e)) => bail!("AP auth: error reading header: {e}"),
            Err(_) => bail!("AP auth: timed out reading header (5s)"),
        }

        let (cmd, size) = self.codec.decode_header(&mut raw_header);
        log::debug!("AP auth: cmd=0x{cmd:02x} size={size}");

        let mut payload = vec![0u8; size];
        let mut mac = [0u8; 4];
        self.stream
            .read_exact(&mut payload)
            .await
            .context("AP auth: reading payload")?;
        self.stream.read_exact(&mut mac).await.context("AP auth: reading MAC")?;
        self.codec.decode_payload(&mut payload, &mac)?;
        let data = payload;
        match cmd {
            0xac => {
                // APWelcome { canonical_username=10, reusable_auth_credentials_type=30,
                //             reusable_auth_credentials=40, ... }
                let welcome = Msg::new(&data);
                let username = welcome.string(10);
                let reusable_type = welcome.uint(30);
                let reusable_data = welcome.bytes(40).to_vec();
                log::info!(
                    "AP: authenticated as '{}' (reusable credentials type {}, {} bytes)",
                    username,
                    reusable_type,
                    reusable_data.len()
                );
                Ok(ApCredentials {
                    username,
                    auth_type: reusable_type,
                    auth_data: reusable_data,
                })
            }
            0xad => {
                // AuthFailure
                let fail = Msg::new(&data);
                let code = fail.uint(1);
                bail!("AP auth rejected (code {code})");
            }
            _ => bail!("AP auth: unexpected response (cmd 0x{cmd:02x})"),
        }
    }
    async fn send_packet(&mut self, cmd: u8, payload: &[u8]) -> Result<()> {
        let encoded = self.codec.encode_packet(cmd, payload);
        self.stream.write_all(&encoded).await.context("AP send")?;
        Ok(())
    }
}

fn compute_keys(shared_secret: &[u8], packets: &[u8]) -> Result<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    let mut data = Vec::with_capacity(100);
    for i in 1u8..=5 {
        let mut mac = HmacSha1::new_from_slice(shared_secret).map_err(|_| anyhow::anyhow!("HMAC key"))?;
        mac.update(packets);
        mac.update(&[i]);
        data.extend_from_slice(&mac.finalize().into_bytes());
    }

    let mut challenge_mac = HmacSha1::new_from_slice(&data[..20]).map_err(|_| anyhow::anyhow!("HMAC challenge"))?;
    challenge_mac.update(packets);

    Ok((
        challenge_mac.finalize().into_bytes().to_vec(),
        data[0x14..0x34].to_vec(),
        data[0x34..0x54].to_vec(),
    ))
}
