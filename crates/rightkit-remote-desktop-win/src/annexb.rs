//! H.264 byte stream (Annex B) handling.

const START: [u8; 4] = [0, 0, 0, 1];

/// Returns `data` as Annex B. Accepts Annex B or four byte length prefixed NAL units; `None` when it is neither.
pub fn to_annex_b(data: &[u8]) -> Option<Vec<u8>> {
    if data.starts_with(&START) {
        return Some(data.to_vec());
    }
    from_lengths(data).or_else(|| data.starts_with(&[0, 0, 1]).then(|| data.to_vec()))
}

fn from_lengths(mut data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len());
    while !data.is_empty() {
        let (head, rest) = data.split_first_chunk::<4>()?;
        let len = u32::from_be_bytes(*head) as usize;
        if len == 0 || len > rest.len() {
            return None;
        }
        out.extend_from_slice(&START);
        out.extend_from_slice(&rest[..len]);
        data = &rest[len..];
    }
    (!out.is_empty()).then_some(out)
}

/// Whether an Annex B stream holds a NAL unit of `kind`.
fn has_nal(data: &[u8], kind: u8) -> bool {
    data.windows(4)
        .any(|w| w[..3] == [0, 0, 1] && w[3] & 0x1f == kind)
}

/// One encoder output as a self-contained access unit: Annex B, and on a keyframe (IDR) the sequence and picture
/// parameter sets from `header` in front when the encoder left them out. Returns the bytes and the keyframe flag.
pub fn access_unit(data: &[u8], header: &[u8]) -> Option<(Vec<u8>, bool)> {
    let unit = to_annex_b(data)?;
    let keyframe = has_nal(&unit, 5);
    if !keyframe || has_nal(&unit, 7) {
        return Some((unit, keyframe));
    }
    let mut whole = to_annex_b(header)?;
    whole.extend_from_slice(&unit);
    Some((whole, keyframe))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_length_prefixed_keyframe_becomes_annex_b_with_parameter_sets_once() {
        let header = [0, 0, 0, 1, 0x67, 9, 0, 0, 0, 1, 0x68, 8];
        let (unit, keyframe) = access_unit(&[0, 0, 0, 2, 0x65, 7], &header).unwrap();
        assert!(keyframe);
        assert_eq!(unit, [&header[..], &[0, 0, 0, 1, 0x65, 7]].concat());
        assert_eq!(access_unit(&unit, &header), Some((unit.clone(), true)));
        assert_eq!(access_unit(&[0, 0, 0, 9, 1], &header), None);
    }
}
