//! Annex-B H.264 access-unit parsing and RTP FU-A packetization.

const NAL_FU_A: u8 = 28;

/// Splits Annex-B bytes into borrowed NAL units without copying encoded frames.
pub(crate) fn annex_b_nals(bytes: &[u8]) -> Vec<&[u8]> {
    fn start(data: &[u8], from: usize) -> Option<(usize, usize)> {
        let mut i = from;
        while i + 3 <= data.len() {
            if data[i..].starts_with(&[0, 0, 1]) { return Some((i, 3)); }
            if i + 4 <= data.len() && data[i..].starts_with(&[0, 0, 0, 1]) { return Some((i, 4)); }
            i += 1;
        }
        None
    }
    let Some((mut begin, mut prefix)) = start(bytes, 0) else {
        return if bytes.is_empty() { Vec::new() } else { vec![bytes] };
    };
    let mut out = Vec::new();
    loop {
        let nal_start = begin + prefix;
        let next = start(bytes, nal_start);
        let end = next.map_or(bytes.len(), |(offset, _)| offset);
        let nal = bytes[nal_start..end].strip_suffix(&[0, 0]).unwrap_or(&bytes[nal_start..end]);
        if !nal.is_empty() { out.push(nal); }
        let Some((offset, size)) = next else { break };
        begin = offset;
        prefix = size;
    }
    out
}
pub(crate) fn packetize_h264(access_unit: &[u8], max_payload: usize) -> Result<Vec<Vec<u8>>, String> {
    if max_payload < 3 { return Err("H264 RTP payload budget must be at least 3 bytes".into()); }
    let mut packets = Vec::new();
    for nal in annex_b_nals(access_unit) {
        if nal.len() <= max_payload {
            packets.push(nal.to_vec());
            continue;
        }
        let (&header, body) = nal.split_first().ok_or("empty H264 NAL")?;
        let indicator = (header & 0xe0) | NAL_FU_A;
        let kind = header & 0x1f;
        let chunk_size = max_payload - 2;
        let chunks = body.chunks(chunk_size);
        let count = chunks.len();
        for (index, chunk) in chunks.enumerate() {
            let mut packet = Vec::with_capacity(chunk.len() + 2);
            packet.push(indicator);
            packet.push(kind | if index == 0 { 0x80 } else { 0 } | if index + 1 == count { 0x40 } else { 0 });
            packet.extend_from_slice(chunk);
            packets.push(packet);
        }
    }
    Ok(packets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packetizes_small_and_fragmented_h264_units() {
        let unit = [0, 0, 0, 1, 0x65, 1, 2, 3, 4, 5, 6, 7];
        let payloads = packetize_h264(&unit, 6).unwrap();
        assert_eq!(payloads, [vec![0x7c, 0x85, 1, 2, 3, 4], vec![0x7c, 0x45, 5, 6, 7]]);
        assert_eq!(packetize_h264(&unit, 64).unwrap(), [vec![0x65, 1, 2, 3, 4, 5, 6, 7]]);
    }

    #[test]
    fn packetization_rejects_unusable_payload_budget() {
        assert!(packetize_h264(&[0, 0, 1, 0x65, 1], 2).is_err());
    }
}
