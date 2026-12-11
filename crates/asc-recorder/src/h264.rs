pub fn split_annex_b_nals(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if i + 4 <= data.len()
            && data[i] == 0
            && data[i + 1] == 0
            && data[i + 2] == 0
            && data[i + 3] == 1
        {
            starts.push((i, i + 4));
            i += 4;
        } else if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push((i, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }

    let mut nals = Vec::with_capacity(starts.len());
    for idx in 0..starts.len() {
        let (_, payload_start) = starts[idx];
        let payload_end = if idx + 1 < starts.len() {
            starts[idx + 1].0
        } else {
            data.len()
        };
        if payload_start < payload_end {
            nals.push(&data[payload_start..payload_end]);
        }
    }
    nals
}

pub fn build_avcc_from_annex_b(config_annex_b: &[u8]) -> Option<Vec<u8>> {
    let nals = split_annex_b_nals(config_annex_b);
    let mut sps_list = Vec::new();
    let mut pps_list = Vec::new();

    for nal in nals {
        if nal.is_empty() {
            continue;
        }
        match nal[0] & 0x1F {
            7 => sps_list.push(nal),
            8 => pps_list.push(nal),
            _ => {}
        }
    }

    let first_sps = *sps_list.first()?;
    if first_sps.len() < 4 || pps_list.is_empty() {
        return None;
    }

    let mut avcc = Vec::with_capacity(32 + first_sps.len());
    avcc.push(1); // configurationVersion
    avcc.push(first_sps[1]); // AVCProfileIndication
    avcc.push(first_sps[2]); // profile_compatibility
    avcc.push(first_sps[3]); // AVCLevelIndication
    avcc.push(0xFF); // 6 bits reserved (111111) + 2 bits lengthSizeMinusOne (3 => 4-byte NAL len)

    avcc.push(0xE0 | (sps_list.len().min(31) as u8));
    for sps in sps_list.iter().take(31) {
        avcc.extend_from_slice(&(sps.len() as u16).to_be_bytes());
        avcc.extend_from_slice(sps);
    }

    avcc.push(pps_list.len().min(255) as u8);
    for pps in pps_list.iter().take(255) {
        avcc.extend_from_slice(&(pps.len() as u16).to_be_bytes());
        avcc.extend_from_slice(pps);
    }

    Some(avcc)
}

pub fn build_hvcc_from_annex_b(config_annex_b: &[u8]) -> Option<Vec<u8>> {
    let nals = split_annex_b_nals(config_annex_b);
    let mut vps_list = Vec::new();
    let mut sps_list = Vec::new();
    let mut pps_list = Vec::new();

    for nal in nals {
        if nal.len() < 2 {
            continue;
        }
        match (nal[0] >> 1) & 0x3F {
            32 => vps_list.push(nal),
            33 => sps_list.push(nal),
            34 => pps_list.push(nal),
            _ => {}
        }
    }

    if sps_list.is_empty() && pps_list.is_empty() {
        return None;
    }

    let mut hvcc = Vec::with_capacity(64);
    hvcc.push(1); // configurationVersion = 1
    hvcc.push(0x01);
    hvcc.extend_from_slice(&[0x60, 0x00, 0x00, 0x00]); // general_profile_compatibility_flags
    hvcc.extend_from_slice(&[0x90, 0x00, 0x00, 0x00, 0x00, 0x00]); // general_constraint_indicator_flags
    hvcc.push(120); // general_level_idc (4.0)
    hvcc.extend_from_slice(&[0xF0, 0x00]); // min_spatial_segmentation_idc
    hvcc.push(0xFC); // parallelismType
    hvcc.push(0xFD); // chromaFormat = 1 (4:2:0)
    hvcc.push(0xF8); // bitDepthLumaMinus8 = 0
    hvcc.push(0xF8); // bitDepthChromaMinus8 = 0
    hvcc.extend_from_slice(&[0x00, 0x00]); // avgFrameRate = 0
    hvcc.push(0x0F);

    let mut arrays: Vec<(u8, &[&[u8]])> = Vec::new();
    if !vps_list.is_empty() {
        arrays.push((32, &vps_list));
    }
    if !sps_list.is_empty() {
        arrays.push((33, &sps_list));
    }
    if !pps_list.is_empty() {
        arrays.push((34, &pps_list));
    }

    hvcc.push(arrays.len() as u8);
    for (nal_type, list) in arrays {
        hvcc.push(0x80 | (nal_type & 0x3F)); // array_completeness=1
        hvcc.extend_from_slice(&(list.len() as u16).to_be_bytes());
        for nal in list {
            hvcc.extend_from_slice(&(nal.len() as u16).to_be_bytes());
            hvcc.extend_from_slice(nal);
        }
    }

    Some(hvcc)
}

pub fn build_opus_head(channels: u16, sample_rate: u32) -> Vec<u8> {
    let mut head = Vec::with_capacity(19);
    head.extend_from_slice(b"OpusHead");
    head.push(1); // Version
    head.push(channels as u8);
    head.extend_from_slice(&312u16.to_le_bytes()); // Pre-skip (standard 48kHz Opus)
    head.extend_from_slice(&sample_rate.to_le_bytes());
    head.extend_from_slice(&0i16.to_le_bytes()); // Output gain
    head.push(0); // Channel mapping family 0 (mono/stereo)
    head
}

pub fn build_flac_codec_private(config: Option<&[u8]>) -> Option<Vec<u8>> {
    let raw = config?;
    if raw.starts_with(b"fLaC") && raw.len() >= 42 {
        return Some(raw[..42].to_vec());
    }
    if raw.len() >= 34 {
        let mut out = Vec::with_capacity(42);
        out.extend_from_slice(b"fLaC");
        out.extend_from_slice(&[0x80, 0x00, 0x00, 0x22]); // Last metadata block, type=STREAMINFO(0), len=34
        out.extend_from_slice(&raw[..34]);
        return Some(out);
    }
    None
}

pub fn annex_b_to_avcc_packet(annex_b: &[u8]) -> Vec<u8> {
    let nals = split_annex_b_nals(annex_b);
    if nals.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(annex_b.len() + nals.len() * 4);
    for nal in nals {
        let len = nal.len() as u32;
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(nal);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_avcc_from_sps_and_pps() {
        let sample = [
            0, 0, 0, 1, 0x67, 0x42, 0xC0, 0x1F, 0xDA, // SPS
            0, 0, 0, 1, 0x68, 0xCE, 0x3C, 0x80,       // PPS
        ];
        let avcc = build_avcc_from_annex_b(&sample).expect("valid avcc");
        assert_eq!(avcc[0], 1);
        assert_eq!(avcc[1], 0x42);
        assert_eq!(avcc[4], 0xFF);
    }

    #[test]
    fn converts_annex_b_to_avcc_lengths() {
        let pkt = [0, 0, 0, 1, 0x65, 0xAA, 0xBB];
        let avcc = annex_b_to_avcc_packet(&pkt);
        assert_eq!(avcc, vec![0, 0, 0, 3, 0x65, 0xAA, 0xBB]);
    }
}
