use aes_gcm::{Aes256Gcm, Nonce as AesNonce, aead::{Aead, KeyInit, Payload}};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

const AES_MODE: &str = "aead_aes256_gcm_rtpsize";
const XCHACHA_MODE: &str = "aead_xchacha20_poly1305_rtpsize";
const RTP_HEADER: usize = 12;
const RTP_VERSION: u8 = 2;
const OPUS_PAYLOAD_TYPE: u8 = 0x78;
const H264_PAYLOAD_TYPE: u8 = 103;
const H264_RTX_PAYLOAD_TYPE: u8 = 104;
const NONCE_SUFFIX_BYTES: usize = 4;
const TAG_BYTES: usize = 16;

/// Authenticated RTP media encryption negotiated by the Discord voice gateway.
pub(crate) struct VoiceRtpCrypto {
    cipher: Cipher,
    next_nonce: u32,
}

enum Cipher {
    Aes256Gcm(Aes256Gcm),
    XChaCha20Poly1305(XChaCha20Poly1305),
}

struct Header {
    authenticated_len: usize,
    encrypted_extension_len: usize,
    payload_type: u8,
    padding: bool,
}

impl VoiceRtpCrypto {
    pub(crate) fn new(mode: &str, secret_key: &[u8]) -> Result<Self, String> {
        let cipher = match mode {
            AES_MODE => Cipher::Aes256Gcm(Aes256Gcm::new_from_slice(secret_key)
                .map_err(|_| "voice AES-GCM key must be 32 bytes")?),
            XCHACHA_MODE => Cipher::XChaCha20Poly1305(XChaCha20Poly1305::new_from_slice(secret_key)
                .map_err(|_| "voice XChaCha20-Poly1305 key must be 32 bytes")?),
            other => return Err(format!("unsupported voice RTP mode: {other}")),
        };
        Ok(Self { cipher, next_nonce: 0 })
    }

    /// Decrypts a Discord rtpsize audio or video packet.
    pub(crate) fn decrypt(&mut self, packet: &[u8]) -> Result<Vec<u8>, String> {
        let header = parse_header(packet)?;
        if !matches!(header.payload_type, OPUS_PAYLOAD_TYPE | H264_PAYLOAD_TYPE | H264_RTX_PAYLOAD_TYPE) {
            return Err(format!("unsupported RTP payload type: {}", header.payload_type));
        }
        let sealed_end = packet.len().checked_sub(NONCE_SUFFIX_BYTES)
            .ok_or("RTP packet is missing its nonce suffix")?;
        if sealed_end < header.authenticated_len + TAG_BYTES {
            return Err("RTP packet is too short for encrypted media".into());
        }
        let suffix = &packet[sealed_end..];
        let mut plaintext = self.open(&packet[..header.authenticated_len], &packet[header.authenticated_len..sealed_end], suffix)?;
        if plaintext.len() < header.encrypted_extension_len {
            return Err("decrypted RTP payload is shorter than its extension body".into());
        }
        let media_start = header.encrypted_extension_len;
        if header.padding {
            let count = usize::from(*plaintext.last().ok_or("empty padded RTP payload")?);
            if count == 0 || count > plaintext.len() - media_start {
                return Err("invalid RTP padding length".into());
            }
            plaintext.truncate(plaintext.len() - count);
        }
        Ok(plaintext.split_off(media_start))
    }

    /// Builds and encrypts a Discord Opus RTP packet.
    pub(crate) fn encrypt(&mut self, sequence: u16, timestamp: u32, ssrc: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        self.encrypt_payload_type(OPUS_PAYLOAD_TYPE, sequence, timestamp, ssrc, payload)
    }

    pub(crate) fn encrypt_payload_type(&mut self, payload_type: u8, sequence: u16, timestamp: u32, ssrc: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        if !matches!(payload_type, OPUS_PAYLOAD_TYPE | H264_PAYLOAD_TYPE | H264_RTX_PAYLOAD_TYPE) {
            return Err(format!("unsupported RTP payload type: {payload_type}"));
        }
        if payload.is_empty() { return Err("voice RTP packet requires a non-empty payload".into()); }
        if self.next_nonce == u32::MAX { return Err("voice RTP nonce suffix exhausted".into()); }
        let mut packet = Vec::with_capacity(RTP_HEADER + payload.len() + TAG_BYTES + NONCE_SUFFIX_BYTES);
        packet.push(RTP_VERSION << 6);
        packet.push(payload_type);
        packet.extend_from_slice(&sequence.to_be_bytes());
        packet.extend_from_slice(&timestamp.to_be_bytes());
        packet.extend_from_slice(&ssrc.to_be_bytes());
        let suffix = self.next_nonce.to_be_bytes();
        self.next_nonce += 1;
        let sealed = self.seal(&packet, payload, &suffix)?;
        packet.extend_from_slice(&sealed);
        packet.extend_from_slice(&suffix);
        Ok(packet)
    }
    /// Builds a Discord screen-share RTP packet with the negotiated one-byte
    /// header extensions. The extension body is encrypted with the video payload.
    pub(crate) fn encrypt_video(
        &mut self, sequence: u16, timestamp: u32, ssrc: u32,
        marker: bool, transport_sequence: u16, payload: &[u8],
    ) -> Result<Vec<u8>, String> {
        if payload.is_empty() { return Err("voice RTP packet requires a non-empty payload".into()); }
        if self.next_nonce == u32::MAX { return Err("voice RTP nonce suffix exhausted".into()); }
        let mut extensions = Vec::with_capacity(12);
        one_byte_extension(&mut extensions, 5, &transport_sequence.to_be_bytes());
        one_byte_extension(&mut extensions, 7, &[1]);
        one_byte_extension(&mut extensions, 11, b"100");
        while extensions.len() % 4 != 0 { extensions.push(0); }
        let mut packet = Vec::with_capacity(16 + extensions.len() + payload.len() + TAG_BYTES + NONCE_SUFFIX_BYTES);
        packet.extend_from_slice(&[0x90, H264_PAYLOAD_TYPE | if marker { 0x80 } else { 0 }]);
        packet.extend_from_slice(&sequence.to_be_bytes());
        packet.extend_from_slice(&timestamp.to_be_bytes());
        packet.extend_from_slice(&ssrc.to_be_bytes());
        packet.extend_from_slice(&0xbedeu16.to_be_bytes());
        packet.extend_from_slice(&u16::try_from(extensions.len() / 4).map_err(|_| "RTP extension body too large")?.to_be_bytes());
        let mut plaintext = Vec::with_capacity(extensions.len() + payload.len());
        plaintext.extend_from_slice(&extensions);
        plaintext.extend_from_slice(payload);
        let suffix = self.next_nonce.to_be_bytes();
        self.next_nonce += 1;
        let sealed = self.seal(&packet, &plaintext, &suffix)?;
        packet.extend_from_slice(&sealed);
        packet.extend_from_slice(&suffix);
        Ok(packet)
    }

    /// Encrypts an RTCP compound packet: its first header and sender SSRC stay in the clear.
    pub(crate) fn encrypt_rtcp(&mut self, packet: &[u8]) -> Result<Vec<u8>, String> {
        if packet.len() <= 8 { return Err("RTCP packet has no body".into()); }
        if self.next_nonce == u32::MAX { return Err("voice RTP nonce suffix exhausted".into()); }
        let (header, body) = packet.split_at(8);
        let suffix = self.next_nonce.to_be_bytes();
        self.next_nonce += 1;
        let sealed = self.seal(header, body, &suffix)?;
        Ok([header, &sealed, &suffix].concat())
    }

    fn seal(&self, aad: &[u8], plaintext: &[u8], suffix: &[u8; NONCE_SUFFIX_BYTES]) -> Result<Vec<u8>, String> {
        match &self.cipher {
            Cipher::Aes256Gcm(cipher) => {
                let mut nonce = [0; 12];
                nonce[..NONCE_SUFFIX_BYTES].copy_from_slice(suffix);
                cipher.encrypt(&AesNonce::from(nonce), Payload { msg: plaintext, aad })
                    .map_err(|_| "RTP AES-GCM encrypt failed".into())
            }
            Cipher::XChaCha20Poly1305(cipher) => {
                let mut nonce = [0; 24];
                nonce[..NONCE_SUFFIX_BYTES].copy_from_slice(suffix);
                cipher.encrypt(&XNonce::from(nonce), Payload { msg: plaintext, aad })
                    .map_err(|_| "RTP XChaCha20-Poly1305 encrypt failed".into())
            }
        }
    }

    fn open(&self, aad: &[u8], sealed: &[u8], suffix: &[u8]) -> Result<Vec<u8>, String> {
        match &self.cipher {
            Cipher::Aes256Gcm(cipher) => {
                let mut nonce = [0; 12];
                nonce[..NONCE_SUFFIX_BYTES].copy_from_slice(suffix);
                cipher.decrypt(&AesNonce::from(nonce), Payload { msg: sealed, aad })
                    .map_err(|_| "RTP AES-GCM decrypt failed".into())
            }
            Cipher::XChaCha20Poly1305(cipher) => {
                let mut nonce = [0; 24];
                nonce[..NONCE_SUFFIX_BYTES].copy_from_slice(suffix);
                cipher.decrypt(&XNonce::from(nonce), Payload { msg: sealed, aad })
                    .map_err(|_| "RTP XChaCha20-Poly1305 decrypt failed".into())
            }
        }
    }
}

fn one_byte_extension(output: &mut Vec<u8>, id: u8, value: &[u8]) {
    output.push((id << 4) | (u8::try_from(value.len()).expect("RTP extension fits u8") - 1));
    output.extend_from_slice(value);
}
pub(crate) fn packet_ssrc(packet: &[u8]) -> Result<u32, String> {
    parse_header(packet)?;
    Ok(u32::from_be_bytes(packet[8..12].try_into().expect("RTP header is at least 12 bytes")))
}

fn parse_header(packet: &[u8]) -> Result<Header, String> {
    if packet.len() < RTP_HEADER { return Err("RTP packet is too short".into()); }
    if packet[0] >> 6 != RTP_VERSION { return Err("unsupported RTP version".into()); }
    if (192..=223).contains(&packet[1]) { return Err("RTP parser received RTCP".into()); }
    let csrc_count = usize::from(packet[0] & 0x0f);
    let mut authenticated_len = RTP_HEADER + csrc_count * 4;
    if packet.len() < authenticated_len { return Err("RTP packet is shorter than its CSRC list".into()); }
    let mut extension_len = 0;
    if packet[0] & 0x10 != 0 {
        if packet.len() < authenticated_len + 4 { return Err("RTP packet is shorter than its extension header".into()); }
        let words = usize::from(u16::from_be_bytes([packet[authenticated_len + 2], packet[authenticated_len + 3]]));
        authenticated_len += 4;
        extension_len = words.checked_mul(4).ok_or("RTP extension length overflow")?;
        if packet.len() < authenticated_len + extension_len { return Err("RTP packet is shorter than its extension body".into()); }
    }
    Ok(Header { authenticated_len, encrypted_extension_len: extension_len,
        payload_type: packet[1] & 0x7f, padding: packet[0] & 0x20 != 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [7; 32];

    #[test]
    fn both_negotiated_modes_round_trip_and_authenticate_header() {
        for mode in [AES_MODE, XCHACHA_MODE] {
            let mut sender = VoiceRtpCrypto::new(mode, &KEY).unwrap();
            let mut receiver = VoiceRtpCrypto::new(mode, &KEY).unwrap();
            let packet = sender.encrypt(42, 960, 0x12345678, &[0xf8, 0xff, 0xfe]).unwrap();
            assert_eq!(receiver.decrypt(&packet).unwrap(), [0xf8, 0xff, 0xfe]);
            let mut tampered = packet;
            tampered[3] ^= 1;
            assert!(receiver.decrypt(&tampered).is_err());
        }
    }
    #[test]
    fn video_payload_type_103_round_trips() {
        let mut sender = VoiceRtpCrypto::new(AES_MODE, &KEY).unwrap();
        let mut receiver = VoiceRtpCrypto::new(AES_MODE, &KEY).unwrap();
        let packet = sender.encrypt_payload_type(H264_PAYLOAD_TYPE, 4, 9_000, 44, &[0x65, 1, 2]).unwrap();
        assert_eq!(packet[1] & 0x7f, H264_PAYLOAD_TYPE);
        assert_eq!(receiver.decrypt(&packet).unwrap(), [0x65, 1, 2]);
    }

    #[test]
    fn encrypted_video_packet_keeps_marker_and_authenticates_discord_extensions() {
        let mut sender = VoiceRtpCrypto::new(AES_MODE, &KEY).unwrap();
        let mut receiver = VoiceRtpCrypto::new(AES_MODE, &KEY).unwrap();
        let packet = sender.encrypt_video(3, 90_000, 44, true, 9, &[0x65, 1, 2]).unwrap();
        assert_eq!(packet[1], 0xe7);
        assert_eq!(u16::from_be_bytes([packet[12], packet[13]]), 0xbede);
        assert_eq!(receiver.decrypt(&packet).unwrap(), [0x65, 1, 2]);
        let mut tampered = packet;
        tampered[20] ^= 1;
        assert!(receiver.decrypt(&tampered).is_err());
    }
    #[test]
    fn rtcp_keeps_its_first_header_clear_and_authenticated() {
        let mut sender = VoiceRtpCrypto::new(AES_MODE, &KEY).unwrap();
        let receiver = VoiceRtpCrypto::new(AES_MODE, &KEY).unwrap();
        let packet = [0x80, 201, 0, 1, 0, 0, 0, 7, 1, 2, 3, 4];
        let sealed = sender.encrypt_rtcp(&packet).unwrap();
        assert_eq!(sealed[..8], packet[..8]);
        let (body, suffix) = sealed[8..].split_at(sealed.len() - 12);
        assert_eq!(receiver.open(&sealed[..8], body, suffix).unwrap(), packet[8..]);
    }

    #[test]
    fn rejects_invalid_mode_key_and_malformed_rtp() {
        assert!(VoiceRtpCrypto::new("unknown", &KEY).is_err());
        assert!(VoiceRtpCrypto::new(AES_MODE, &[0; 31]).is_err());
        let mut crypto = VoiceRtpCrypto::new(AES_MODE, &KEY).unwrap();
        assert!(crypto.decrypt(&[0; 12]).is_err());
    }
}
