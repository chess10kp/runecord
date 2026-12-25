use opus::{Application, Channels, Decoder, Encoder, SampleRate};

const CHANNELS: usize = 2;
const MAX_FRAME_SAMPLES: usize = 5_760;
const MAX_PACKET_BYTES: usize = 4_000;

/// 48 kHz stereo Opus encoder for our microphone.
pub(crate) struct VoiceOpusEncoder(Encoder);

impl VoiceOpusEncoder {
    pub(crate) fn new() -> Result<Self, String> {
        Encoder::new(Channels::Stereo, SampleRate::Hz48000, Application::Voip)
            .map(Self)
            .map_err(|error| format!("could not create Opus encoder: {error:?}"))
    }

    /// Encodes interleaved stereo float PCM; Opus accepts 2.5–120 ms frame sizes.
    pub(crate) fn encode(&mut self, pcm: &[f32]) -> Result<Vec<u8>, String> {
        if pcm.is_empty() || pcm.len() % CHANNELS != 0 || pcm.len() / CHANNELS > MAX_FRAME_SAMPLES {
            return Err("invalid interleaved stereo PCM frame length".into());
        }
        let mut output = vec![0; MAX_PACKET_BYTES];
        let size = self.0.encode_float_to_slice(pcm, &mut output)
            .map_err(|error| format!("Opus encode failed: {error:?}"))?;
        output.truncate(size);
        Ok(output)
    }
}

/// Opus decoder for one remote speaker's stream.
pub(crate) struct VoiceOpusDecoder(Decoder);

impl VoiceOpusDecoder {
    pub(crate) fn new() -> Result<Self, String> {
        Decoder::new(Channels::Stereo, SampleRate::Hz48000)
            .map(Self)
            .map_err(|error| format!("could not create Opus decoder: {error:?}"))
    }

    /// Decodes one Opus packet into interleaved stereo float PCM.
    pub(crate) fn decode(&mut self, packet: &[u8]) -> Result<Vec<f32>, String> {
        if packet.is_empty() { return Err("cannot decode an empty Opus packet".into()); }
        let mut output = vec![0.0; MAX_FRAME_SAMPLES * CHANNELS];
        let frames_per_channel = self.0.decode_float_to_slice(packet, &mut output, false)
            .map_err(|error| format!("Opus decode failed: {error:?}"))?;
        output.truncate(frames_per_channel * CHANNELS);
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opus_encodes_and_decodes_a_20ms_stereo_frame() {
        let pcm: Vec<f32> = (0..1_920).map(|i| {
            let sample = (i / 2) as f32;
            (sample * 0.018).sin() * 0.25
        }).collect();
        let packet = VoiceOpusEncoder::new().unwrap().encode(&pcm).unwrap();
        assert!(!packet.is_empty());
        let decoded = VoiceOpusDecoder::new().unwrap().decode(&packet).unwrap();
        assert_eq!(decoded.len(), pcm.len());
        assert!(decoded.iter().all(|sample| sample.is_finite()));
    }

    #[test]
    fn opus_rejects_invalid_input_lengths_and_empty_packets() {
        assert!(VoiceOpusEncoder::new().unwrap().encode(&[0.0]).is_err());
        assert!(VoiceOpusDecoder::new().unwrap().decode(&[]).is_err());
    }
}
