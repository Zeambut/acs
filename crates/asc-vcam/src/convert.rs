pub fn bgra_to_nv12(
    bgra: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
) -> Vec<u8> {
    let y_size = dst_w * dst_h;
    let uv_size = dst_w * (dst_h / 2);
    let mut nv12 = vec![0u8; y_size + uv_size];

    let copy_w = src_w.min(dst_w);
    let copy_h = src_h.min(dst_h);

    for row in 0..copy_h {
        let src_row = row * src_w * 4;
        let y_row = row * dst_w;
        let uv_row = y_size + (row >> 1) * dst_w;

        for col in 0..copy_w {
            let idx = src_row + col * 4;
            if idx + 2 >= bgra.len() {
                break;
            }
            let b = bgra[idx] as i32;
            let g = bgra[idx + 1] as i32;
            let r = bgra[idx + 2] as i32;

            let y = (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16).clamp(16, 235) as u8;
            nv12[y_row + col] = y;

            if (row & 1) == 0 && (col & 1) == 0 {
                let u = (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128).clamp(16, 240) as u8;
                let v = (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128).clamp(16, 240) as u8;
                nv12[uv_row + col] = u;
                if col + 1 < dst_w {
                    nv12[uv_row + col + 1] = v;
                }
            }
        }
    }

    nv12
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_bgra_to_nv12_size_and_values() {
        let bgra = [255u8; 16];
        let nv12 = bgra_to_nv12(&bgra, 2, 2, 2, 2);
        assert_eq!(nv12.len(), 6); // 4 Y + 2 UV
        assert_eq!(&nv12[0..4], &[235, 235, 235, 235]);
        assert_eq!(&nv12[4..6], &[128, 128]);
    }
}
