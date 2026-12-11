pub fn encode_vint_size(value: u64) -> Vec<u8> {
    if value < (1 << 7) - 1 {
        vec![(value as u8) | 0x80]
    } else if value < (1 << 14) - 1 {
        let v = (value as u16) | 0x4000;
        v.to_be_bytes().to_vec()
    } else if value < (1 << 21) - 1 {
        let v = (value as u32) | 0x20_0000;
        v.to_be_bytes()[1..].to_vec()
    } else if value < (1 << 28) - 1 {
        let v = (value as u32) | 0x1000_0000;
        v.to_be_bytes().to_vec()
    } else {
        let v = value | 0x0100_0000_0000_0000;
        v.to_be_bytes().to_vec()
    }
}

pub fn write_element(out: &mut Vec<u8>, id: &[u8], payload: &[u8]) {
    out.extend_from_slice(id);
    out.extend_from_slice(&encode_vint_size(payload.len() as u64));
    out.extend_from_slice(payload);
}

pub fn write_uint(out: &mut Vec<u8>, id: &[u8], value: u64) {
    let bytes = value.to_be_bytes();
    let first_non_zero = bytes.iter().position(|&b| b != 0).unwrap_or(7);
    write_element(out, id, &bytes[first_non_zero..]);
}

pub fn write_str(out: &mut Vec<u8>, id: &[u8], s: &str) {
    write_element(out, id, s.as_bytes());
}

pub fn write_f64(out: &mut Vec<u8>, id: &[u8], value: f64) {
    write_element(out, id, &value.to_be_bytes());
}

pub const UNKNOWN_SIZE_8: [u8; 8] = [0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
