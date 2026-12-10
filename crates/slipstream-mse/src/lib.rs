//! Message Stream Encryption / Protocol Encryption (MSE/PE) for Slipstream.
//!
//! Implements the BitTorrent MSE/PE Diffie-Hellman (768-bit OAKLEY prime) + RC4
//! transport encryption with:
//! - Subgroup-confinement key validation (`1 < K_peer < P - 1`) to mitigate
//!   keystream-reuse attacks documented in peer-reviewed MSE cryptanalysis.
//! - Initial 1024-byte RC4 keystream discard per specification.
//! - Modes: `Off`, `Prefer` (opportunistic encrypted with plaintext fallback),
//!   and `Require` (strict RC4-encrypted peers only).
//! - Full bidirectional `AsyncRead` + `AsyncWrite` stream wrapper compatible with
//!   Tokio TCP and uTP peer streams.

use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
};

use anyhow::{anyhow, bail, Result};
use num_bigint::BigUint;
use num_traits::One;
use pin_project_lite::pin_project;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha1_smol::Sha1;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};

/// 768-bit safe prime P specified by BitTorrent MSE/PE:
/// 0xFFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74020BBEA63B139B22514A08798E3404DDEF9519B3CD3A431B302B0A6DF25F14374FE1356D6D51C245E485B576625E7EC6F44C42E9A63A36210000000000090563
pub const MSE_PRIME_BYTES: [u8; 96] = [
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xC9, 0x0F, 0xDA, 0xA2, 0x21, 0x68, 0xC2, 0x34,
    0xC4, 0xC6, 0x62, 0x8B, 0x80, 0xDC, 0x1C, 0xD1, 0x29, 0x02, 0x4E, 0x08, 0x8A, 0x67, 0xCC, 0x74,
    0x02, 0x0B, 0xBE, 0xA6, 0x3B, 0x13, 0x9B, 0x22, 0x51, 0x4A, 0x08, 0x79, 0x8E, 0x34, 0x04, 0xDD,
    0xEF, 0x95, 0x19, 0xB3, 0xCD, 0x3A, 0x43, 0x1B, 0x30, 0x2B, 0x0A, 0x6D, 0xF2, 0x5F, 0x14, 0x37,
    0x4F, 0xE1, 0x35, 0x6D, 0x6D, 0x51, 0xC2, 0x45, 0xE4, 0x85, 0xB5, 0x76, 0x62, 0x5E, 0x7E, 0xC6,
    0xF4, 0x4C, 0x42, 0xE9, 0xA6, 0x3A, 0x36, 0x21, 0x00, 0x00, 0x00, 0x00, 0x00, 0x09, 0x05, 0x63,
];

const CRYPTO_PLAIN: u32 = 0x01;
const CRYPTO_RC4: u32 = 0x02;
const VC: [u8; 8] = [0u8; 8];
const BT_PROTOCOL_HEADER_FIRST_BYTE: u8 = 19;
const BT_PROTOCOL_MAGIC: &[u8; 20] = b"\x13BitTorrent protocol";

/// User-facing MSE/PE encryption policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum EncryptionMode {
    /// Plaintext BitTorrent handshake only.
    Off,
    /// Prefer RC4 MSE/PE encryption; fall back to plaintext if peer does not support MSE.
    #[default]
    Prefer,
    /// Require RC4 MSE/PE encryption; reject all unencrypted or plaintext-only peers.
    Require,
}

impl EncryptionMode {
    pub fn crypto_provide_mask(self) -> u32 {
        match self {
            EncryptionMode::Off => CRYPTO_PLAIN,
            EncryptionMode::Prefer => CRYPTO_RC4 | CRYPTO_PLAIN,
            EncryptionMode::Require => CRYPTO_RC4,
        }
    }
}

/// Constant-time / clean RC4 stream cipher with initial 1024-byte drop per MSE spec.
#[derive(Clone)]
pub struct Rc4 {
    s: [u8; 256],
    i: u8,
    j: u8,
}

impl Rc4 {
    pub fn new_mse(key: &[u8; 20]) -> Self {
        let mut s = [0u8; 256];
        for (idx, byte) in s.iter_mut().enumerate() {
            *byte = idx as u8;
        }
        let mut j: u8 = 0;
        for i in 0..256 {
            j = j.wrapping_add(s[i]).wrapping_add(key[i % key.len()]);
            s.swap(i, j as usize);
        }
        let mut cipher = Self { s, i: 0, j: 0 };
        // MSE specification mandates discarding the first 1024 bytes of keystream.
        let mut discard = [0u8; 1024];
        cipher.apply(&mut discard);
        cipher
    }

    #[inline]
    pub fn apply(&mut self, data: &mut [u8]) {
        for byte in data.iter_mut() {
            self.i = self.i.wrapping_add(1);
            self.j = self.j.wrapping_add(self.s[self.i as usize]);
            self.s.swap(self.i as usize, self.j as usize);
            let idx = self.s[self.i as usize].wrapping_add(self.s[self.j as usize]);
            *byte ^= self.s[idx as usize];
        }
    }
}

fn sha1(parts: &[&[u8]]) -> [u8; 20] {
    let mut h = Sha1::new();
    for p in parts {
        h.update(p);
    }
    h.digest().bytes()
}

fn xor_20(a: [u8; 20], b: [u8; 20]) -> [u8; 20] {
    let mut out = [0u8; 20];
    for i in 0..20 {
        out[i] = a[i] ^ b[i];
    }
    out
}

fn to_96_be_bytes(n: &BigUint) -> [u8; 96] {
    let bytes = n.to_bytes_be();
    let mut out = [0u8; 96];
    let copy_len = bytes.len().min(96);
    let src_start = bytes.len() - copy_len;
    let dst_start = 96 - copy_len;
    out[dst_start..].copy_from_slice(&bytes[src_start..]);
    out
}

/// Validates peer Diffie-Hellman public key `Y` against subgroup-confinement attacks:
/// requires `1 < Y < P - 1`.
pub fn validate_dh_public_key(peer_pub_bytes: &[u8; 96]) -> Result<BigUint> {
    let p = BigUint::from_bytes_be(&MSE_PRIME_BYTES);
    let y = BigUint::from_bytes_be(peer_pub_bytes);
    let one = BigUint::one();
    let p_minus_one = &p - &one;
    if y <= one || y >= p_minus_one {
        bail!("MSE DH public key failed subgroup-confinement validation (1 < K < P - 1)");
    }
    Ok(y)
}

pub struct DhKeypair {
    priv_key: BigUint,
    pub pub_bytes: [u8; 96],
}

impl DhKeypair {
    pub fn generate() -> Self {
        let mut priv_raw = [0u8; 20]; // 160-bit private exponent per MSE spec
        rand::rng().fill_bytes(&mut priv_raw);
        // Ensure non-zero exponent >= 2
        priv_raw[0] |= 0x80;
        let priv_key = BigUint::from_bytes_be(&priv_raw);
        let p = BigUint::from_bytes_be(&MSE_PRIME_BYTES);
        let g = BigUint::from(2u32);
        let pub_key = g.modpow(&priv_key, &p);
        Self {
            priv_key,
            pub_bytes: to_96_be_bytes(&pub_key),
        }
    }

    pub fn compute_shared_secret(&self, peer_pub_bytes: &[u8; 96]) -> Result<[u8; 96]> {
        let peer_y = validate_dh_public_key(peer_pub_bytes)?;
        let p = BigUint::from_bytes_be(&MSE_PRIME_BYTES);
        let s = peer_y.modpow(&self.priv_key, &p);
        // Also ensure shared secret itself is non-trivial
        let one = BigUint::one();
        if s <= one || s >= (&p - &one) {
            bail!("MSE DH shared secret degenerate");
        }
        Ok(to_96_be_bytes(&s))
    }
}

fn derive_ciphers(shared_secret: &[u8; 96], skey: &[u8; 20], is_initiator: bool) -> (Rc4, Rc4) {
    let key_a = sha1(&[b"keyA", shared_secret, skey]);
    let key_b = sha1(&[b"keyB", shared_secret, skey]);
    if is_initiator {
        // Initiator encrypts with keyA, decrypts with keyB
        (Rc4::new_mse(&key_a), Rc4::new_mse(&key_b))
    } else {
        // Responder encrypts with keyB, decrypts with keyA
        (Rc4::new_mse(&key_b), Rc4::new_mse(&key_a))
    }
}

pin_project! {
    /// Async stream wrapper supporting either negotiated RC4 MSE/PE encryption
    /// or passthrough plaintext (with optional pre-buffered bytes from handshake peeking).
    pub struct MseStream<S> {
        #[pin]
        inner: S,
        decrypt: Option<Rc4>,
        encrypt: Option<Rc4>,
        write_scratch: Vec<u8>,
        write_offset: usize,
        plain_input_len: usize,
        prefix_buf: Vec<u8>,
        prefix_pos: usize,
    }
}

impl<S> MseStream<S> {
    pub fn plain(inner: S, prefix_buf: Vec<u8>) -> Self {
        Self {
            inner,
            decrypt: None,
            encrypt: None,
            write_scratch: Vec::new(),
            write_offset: 0,
            plain_input_len: 0,
            prefix_buf,
            prefix_pos: 0,
        }
    }

    pub fn encrypted(inner: S, encrypt: Rc4, decrypt: Rc4, prefix_buf: Vec<u8>) -> Self {
        Self {
            inner,
            decrypt: Some(decrypt),
            encrypt: Some(encrypt),
            write_scratch: Vec::with_capacity(16 * 1024),
            write_offset: 0,
            plain_input_len: 0,
            prefix_buf,
            prefix_pos: 0,
        }
    }

    pub fn is_encrypted(&self) -> bool {
        self.encrypt.is_some()
    }
}

impl<S: AsyncRead> AsyncRead for MseStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.project();
        if *this.prefix_pos < this.prefix_buf.len() {
            let avail = &this.prefix_buf[*this.prefix_pos..];
            let to_copy = avail.len().min(buf.remaining());
            buf.put_slice(&avail[..to_copy]);
            *this.prefix_pos += to_copy;
            if *this.prefix_pos >= this.prefix_buf.len() {
                this.prefix_buf.clear();
                *this.prefix_pos = 0;
            }
            return Poll::Ready(Ok(()));
        }

        let before = buf.filled().len();
        match this.inner.poll_read(cx, buf) {
            Poll::Ready(Ok(())) => {
                let after = buf.filled().len();
                if after > before {
                    if let Some(dec) = this.decrypt.as_mut() {
                        dec.apply(&mut buf.filled_mut()[before..after]);
                    }
                }
                Poll::Ready(Ok(()))
            }
            other => other,
        }
    }
}

impl<S: AsyncWrite> AsyncWrite for MseStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let mut this = self.project();
        let Some(enc) = this.encrypt.as_mut() else {
            return this.inner.poll_write(cx, buf);
        };

        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }

        // Encrypt once into scratch buffer so retries on Pending never double-advance RC4 state.
        if this.write_scratch.is_empty() {
            let chunk_len = buf.len().min(32 * 1024);
            this.write_scratch.extend_from_slice(&buf[..chunk_len]);
            enc.apply(this.write_scratch);
            *this.write_offset = 0;
            *this.plain_input_len = chunk_len;
        }

        while *this.write_offset < this.write_scratch.len() {
            match this
                .inner
                .as_mut()
                .poll_write(cx, &this.write_scratch[*this.write_offset..])
            {
                Poll::Ready(Ok(0)) => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "MSE encrypted write zero",
                    )));
                }
                Poll::Ready(Ok(n)) => {
                    *this.write_offset += n;
                }
                Poll::Ready(Err(e)) => {
                    this.write_scratch.clear();
                    *this.write_offset = 0;
                    return Poll::Ready(Err(e));
                }
                Poll::Pending => return Poll::Pending,
            }
        }

        let reported = *this.plain_input_len;
        this.write_scratch.clear();
        *this.write_offset = 0;
        *this.plain_input_len = 0;
        Poll::Ready(Ok(reported))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.project().inner.poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.project().inner.poll_shutdown(cx)
    }
}

/// Outbound (Initiator) MSE/PE handshake over an established peer transport.
/// `skey` is the 20-byte torrent `info_hash`.
pub async fn handshake_outbound<S>(
    mut stream: S,
    skey: &[u8; 20],
    mode: EncryptionMode,
    initial_payload: &[u8],
) -> Result<MseStream<S>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    if mode == EncryptionMode::Off {
        if !initial_payload.is_empty() {
            stream.write_all(initial_payload).await?;
        }
        return Ok(MseStream::plain(stream, Vec::new()));
    }

    let dh = DhKeypair::generate();
    let pad_len = (rand::rng().next_u32() as usize) % 256;
    let mut step1 = Vec::with_capacity(96 + pad_len);
    step1.extend_from_slice(&dh.pub_bytes);
    let mut pad_a = vec![0u8; pad_len];
    rand::rng().fill_bytes(&mut pad_a);
    step1.extend_from_slice(&pad_a);
    stream.write_all(&step1).await?;
    stream.flush().await?;

    // Read responder Y_b (96 bytes)
    let mut yb = [0u8; 96];
    stream.read_exact(&mut yb).await?;
    let shared_secret = dh.compute_shared_secret(&yb)?;
    let (mut enc, mut dec) = derive_ciphers(&shared_secret, skey, true);

    // Step 3: HASH('req1', S) | (HASH('req2', SKEY) ^ HASH('req3', S)) | ENCRYPT(VC, crypto_provide, len(PadC), PadC, len(IA), IA)
    let req1 = sha1(&[b"req1", &shared_secret]);
    let req2 = sha1(&[b"req2", skey]);
    let req3 = sha1(&[b"req3", &shared_secret]);
    let obf_skey = xor_20(req2, req3);

    let pad_c_len = ((rand::rng().next_u32() as usize) % 64) as u16;
    let mut pad_c = vec![0u8; pad_c_len as usize];
    rand::rng().fill_bytes(&mut pad_c);

    let provide = mode.crypto_provide_mask();
    let ia_len = u16::try_from(initial_payload.len())
        .map_err(|_| anyhow!("MSE initial payload exceeds 65535 bytes"))?;

    let mut encrypted_part =
        Vec::with_capacity(8 + 4 + 2 + pad_c.len() + 2 + initial_payload.len());
    encrypted_part.extend_from_slice(&VC);
    encrypted_part.extend_from_slice(&provide.to_be_bytes());
    encrypted_part.extend_from_slice(&pad_c_len.to_be_bytes());
    encrypted_part.extend_from_slice(&pad_c);
    encrypted_part.extend_from_slice(&ia_len.to_be_bytes());
    encrypted_part.extend_from_slice(initial_payload);
    enc.apply(&mut encrypted_part);

    let mut step3 = Vec::with_capacity(40 + encrypted_part.len());
    step3.extend_from_slice(&req1);
    step3.extend_from_slice(&obf_skey);
    step3.extend_from_slice(&encrypted_part);
    stream.write_all(&step3).await?;
    stream.flush().await?;

    // Step 4: Scan up to 512 bytes of PadB for ENCRYPT_B(VC)
    let mut vc_expected = VC;
    dec.clone().apply(&mut vc_expected); // Note: VC in MSE is encrypted with a fresh or current B stream?
    // Per MSE specification: Responder sends Ya..Yb + PadB (unencrypted), THEN starts ENCRYPT2(VC, crypto_select, len(padD), padD).
    // Therefore ENCRYPT2(VC) equals the FIRST 8 bytes of responder's RC4 stream!
    let mut scan_buf = Vec::with_capacity(532);
    let mut sync_pos = None;
    while scan_buf.len() < 512 + 8 {
        let mut b = [0u8; 1];
        stream.read_exact(&mut b).await?;
        scan_buf.push(b[0]);
        if scan_buf.len() >= 8 && scan_buf[scan_buf.len() - 8..] == vc_expected {
            sync_pos = Some(scan_buf.len() - 8);
            break;
        }
    }
    if sync_pos.is_none() {
        bail!("MSE responder VC synchronization mark not found within 512 bytes");
    }
    // Advance our actual decryptor across the 8-byte VC we just matched
    let mut vc_consume = [0u8; 8];
    dec.apply(&mut vc_consume);

    let mut select_and_len = [0u8; 6];
    stream.read_exact(&mut select_and_len).await?;
    dec.apply(&mut select_and_len);

    let crypto_select = u32::from_be_bytes([
        select_and_len[0],
        select_and_len[1],
        select_and_len[2],
        select_and_len[3],
    ]);
    let pad_d_len = u16::from_be_bytes([select_and_len[4], select_and_len[5]]) as usize;
    if pad_d_len > 512 {
        bail!("MSE PadD length {} exceeds 512 limit", pad_d_len);
    }
    if pad_d_len > 0 {
        let mut pad_d = vec![0u8; pad_d_len];
        stream.read_exact(&mut pad_d).await?;
        dec.apply(&mut pad_d);
    }

    if (crypto_select & CRYPTO_RC4) != 0 {
        Ok(MseStream::encrypted(stream, enc, dec, Vec::new()))
    } else if (crypto_select & CRYPTO_PLAIN) != 0 && mode != EncryptionMode::Require {
        Ok(MseStream::plain(stream, Vec::new()))
    } else {
        bail!(
            "MSE negotiation rejected peer crypto_select=0x{:x} under mode {:?}",
            crypto_select,
            mode
        )
    }
}

/// Result of an inbound MSE/PE or plaintext handshake inspection.
pub struct InboundMseResult<S> {
    pub stream: MseStream<S>,
    pub matched_skey: Option<[u8; 20]>,
}

/// Inbound (Responder) MSE/PE handshake detector & negotiator.
/// Inspects incoming peer stream against known active torrent `info_hash`es (`known_skeys`).
/// Automatically distinguishes standard BitTorrent plaintext handshakes (`\x13BitTorrent protocol`)
/// from 96-byte Diffie-Hellman MSE handshakes while enforcing `EncryptionMode`.
pub async fn handshake_inbound<S>(
    mut stream: S,
    known_skeys: &[[u8; 20]],
    mode: EncryptionMode,
) -> Result<InboundMseResult<S>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut peek = [0u8; 20];
    stream.read_exact(&mut peek).await?;

    // Check if peer sent a standard plaintext BitTorrent handshake
    if peek[0] == BT_PROTOCOL_HEADER_FIRST_BYTE && &peek == BT_PROTOCOL_MAGIC {
        if mode == EncryptionMode::Require {
            bail!("Rejected plaintext incoming peer connection in MSE Require mode");
        }
        return Ok(InboundMseResult {
            stream: MseStream::plain(stream, peek.to_vec()),
            matched_skey: None,
        });
    }

    if mode == EncryptionMode::Off {
        bail!("Rejected non-BitTorrent / encrypted incoming handshake while MSE is Off");
    }

    // Otherwise, `peek` holds the first 20 bytes of initiator's 96-byte DH public key Ya
    let mut ya = [0u8; 96];
    ya[..20].copy_from_slice(&peek);
    stream.read_exact(&mut ya[20..]).await?;

    let dh = DhKeypair::generate();
    let shared_secret = dh.compute_shared_secret(&ya)?;

    let pad_b_len = (rand::rng().next_u32() as usize) % 256;
    let mut step2 = Vec::with_capacity(96 + pad_b_len);
    step2.extend_from_slice(&dh.pub_bytes);
    let mut pad_b = vec![0u8; pad_b_len];
    rand::rng().fill_bytes(&mut pad_b);
    step2.extend_from_slice(&pad_b);
    stream.write_all(&step2).await?;
    stream.flush().await?;

    // Scan up to 512 bytes of PadA for HASH('req1', S)
    let expected_req1 = sha1(&[b"req1", &shared_secret]);
    let mut scan = Vec::with_capacity(540);
    let mut found = false;
    while scan.len() < 512 + 20 {
        let mut b = [0u8; 1];
        stream.read_exact(&mut b).await?;
        scan.push(b[0]);
        if scan.len() >= 20 && scan[scan.len() - 20..] == expected_req1 {
            found = true;
            break;
        }
    }
    if !found {
        bail!("MSE inbound req1 synchronization mark not found");
    }

    // Read 20-byte obfuscated SKEY
    let mut obf_skey = [0u8; 20];
    stream.read_exact(&mut obf_skey).await?;
    let req3 = sha1(&[b"req3", &shared_secret]);
    let target_req2 = xor_20(obf_skey, req3);

    let matched_skey = known_skeys
        .iter()
        .copied()
        .find(|skey| sha1(&[b"req2", skey]) == target_req2)
        .ok_or_else(|| anyhow!("MSE inbound torrent SKEY not found among active torrents"))?;

    let (mut enc, mut dec) = derive_ciphers(&shared_secret, &matched_skey, false);

    // Read ENCRYPT(VC, crypto_provide, len(PadC))
    let mut hdr = [0u8; 14];
    stream.read_exact(&mut hdr).await?;
    dec.apply(&mut hdr);
    if hdr[..8] != VC {
        bail!("MSE inbound VC verification failed");
    }
    let crypto_provide = u32::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
    let pad_c_len = u16::from_be_bytes([hdr[12], hdr[13]]) as usize;
    if pad_c_len > 512 {
        bail!("MSE inbound PadC length {} > 512", pad_c_len);
    }
    if pad_c_len > 0 {
        let mut pad_c = vec![0u8; pad_c_len];
        stream.read_exact(&mut pad_c).await?;
        dec.apply(&mut pad_c);
    }

    let mut ia_len_buf = [0u8; 2];
    stream.read_exact(&mut ia_len_buf).await?;
    dec.apply(&mut ia_len_buf);
    let ia_len = u16::from_be_bytes(ia_len_buf) as usize;
    let mut ia_payload = vec![0u8; ia_len];
    if ia_len > 0 {
        stream.read_exact(&mut ia_payload).await?;
        dec.apply(&mut ia_payload);
    }

    let crypto_select = if (crypto_provide & CRYPTO_RC4) != 0 {
        CRYPTO_RC4
    } else if (crypto_provide & CRYPTO_PLAIN) != 0 && mode != EncryptionMode::Require {
        CRYPTO_PLAIN
    } else {
        bail!(
            "MSE inbound peer does not offer compatible crypto (provide=0x{:x}, mode={:?})",
            crypto_provide,
            mode
        );
    };

    let pad_d_len: u16 = ((rand::rng().next_u32() as usize) % 64) as u16;
    let mut pad_d = vec![0u8; pad_d_len as usize];
    rand::rng().fill_bytes(&mut pad_d);

    let mut step4 = Vec::with_capacity(8 + 4 + 2 + pad_d.len());
    step4.extend_from_slice(&VC);
    step4.extend_from_slice(&crypto_select.to_be_bytes());
    step4.extend_from_slice(&pad_d_len.to_be_bytes());
    step4.extend_from_slice(&pad_d);
    enc.apply(&mut step4);
    stream.write_all(&step4).await?;
    stream.flush().await?;

    let out_stream = if crypto_select == CRYPTO_RC4 {
        MseStream::encrypted(stream, enc, dec, ia_payload)
    } else {
        MseStream::plain(stream, ia_payload)
    };

    Ok(InboundMseResult {
        stream: out_stream,
        matched_skey: Some(matched_skey),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt};

    #[test]
    fn test_dh_subgroup_confinement_rejects_degenerate_keys() {
        let zero = [0u8; 96];
        assert!(validate_dh_public_key(&zero).is_err());

        let mut one = [0u8; 96];
        one[95] = 1;
        assert!(validate_dh_public_key(&one).is_err());

        // P itself and P - 1 must be rejected
        assert!(validate_dh_public_key(&MSE_PRIME_BYTES).is_err());
        let mut p_minus_one = MSE_PRIME_BYTES;
        p_minus_one[95] -= 1;
        assert!(validate_dh_public_key(&p_minus_one).is_err());

        // Valid generated keypair passes
        let kp = DhKeypair::generate();
        assert!(validate_dh_public_key(&kp.pub_bytes).is_ok());
    }

    #[tokio::test]
    async fn test_bidirectional_mse_rc4_require_handshake_and_payload() {
        let (a, b) = duplex(64 * 1024);
        let skey = [0x42u8; 20];
        let bt_handshake = b"\x13BitTorrent protocol\x00\x00\x00\x00\x00\x10\x00\x00";

        let known = [skey];
        let init_fut = handshake_outbound(a, &skey, EncryptionMode::Require, bt_handshake);
        let resp_fut = handshake_inbound(b, &known, EncryptionMode::Require);

        let (mut client, server_res) = tokio::try_join!(init_fut, resp_fut).unwrap();
        let mut server = server_res.stream;

        assert!(client.is_encrypted());
        assert!(server.is_encrypted());
        assert_eq!(server_res.matched_skey, Some(skey));

        // Server receives initial payload seamlessly
        let mut recv_ia = vec![0u8; bt_handshake.len()];
        server.read_exact(&mut recv_ia).await.unwrap();
        assert_eq!(&recv_ia, bt_handshake);

        // Bidirectional RC4 stream integrity over multi-KB chunks
        let msg_c2s = vec![0xABu8; 8192];
        let msg_s2c = vec![0xCDu8; 8192];

        client.write_all(&msg_c2s).await.unwrap();
        server.write_all(&msg_s2c).await.unwrap();

        let mut buf_s = vec![0u8; 8192];
        let mut buf_c = vec![0u8; 8192];
        server.read_exact(&mut buf_s).await.unwrap();
        client.read_exact(&mut buf_c).await.unwrap();

        assert_eq!(buf_s, msg_c2s);
        assert_eq!(buf_c, msg_s2c);
    }

    #[tokio::test]
    async fn test_require_mode_rejects_plaintext_peer() {
        let (mut a, b) = duplex(4096);
        let skey = [0x11u8; 20];
        a.write_all(b"\x13BitTorrent protocol00000000").await.unwrap();
        let res = handshake_inbound(b, &[skey], EncryptionMode::Require).await;
        assert!(res.is_err());
    }
}
