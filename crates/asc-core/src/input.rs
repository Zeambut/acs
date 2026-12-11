pub mod android_keycode {
    pub const HOME: u32 = 3;
    pub const BACK: u32 = 4;
    pub const DPAD_UP: u32 = 19;
    pub const DPAD_DOWN: u32 = 20;
    pub const DPAD_LEFT: u32 = 21;
    pub const DPAD_RIGHT: u32 = 22;
    pub const VOLUME_UP: u32 = 24;
    pub const VOLUME_DOWN: u32 = 25;
    pub const POWER: u32 = 26;
    pub const TAB: u32 = 61;
    pub const SPACE: u32 = 62;
    pub const ENTER: u32 = 66;
    pub const DEL: u32 = 67; // Backspace
    pub const GRAVE: u32 = 68;
    pub const MINUS: u32 = 69;
    pub const EQUALS: u32 = 70;
    pub const LEFT_BRACKET: u32 = 71;
    pub const RIGHT_BRACKET: u32 = 72;
    pub const BACKSLASH: u32 = 73;
    pub const SEMICOLON: u32 = 74;
    pub const APOSTROPHE: u32 = 75;
    pub const SLASH: u32 = 76;
    pub const COMMA: u32 = 55;
    pub const PERIOD: u32 = 56;
    pub const PAGE_UP: u32 = 92;
    pub const PAGE_DOWN: u32 = 93;
    pub const ESCAPE: u32 = 111;
    pub const FORWARD_DEL: u32 = 112;
    pub const MOVE_HOME: u32 = 122;
    pub const MOVE_END: u32 = 123;
    pub const APP_SWITCH: u32 = 187; // Recents
    pub const WAKEUP: u32 = 224;
    pub const PASTE: u32 = 279;

    pub const META_ALT_ON: u32 = 0x02;
    pub const META_SHIFT_ON: u32 = 0x01;
    pub const META_CTRL_ON: u32 = 0x1000;
    pub const META_META_ON: u32 = 0x10000;
}

pub fn map_key_name_to_android(key: &str) -> Option<u32> {
    let lower = key.to_ascii_lowercase();
    if lower.len() == 1 {
        let b = lower.as_bytes()[0];
        if b.is_ascii_lowercase() {
            return Some(29 + (b - b'a') as u32);
        }
        if b.is_ascii_digit() {
            return Some(7 + (b - b'0') as u32);
        }
    }

    match lower.as_str() {
        "enter" | "return" => Some(android_keycode::ENTER),
        "backspace" => Some(android_keycode::DEL),
        "delete" => Some(android_keycode::FORWARD_DEL),
        "escape" | "esc" => Some(android_keycode::ESCAPE),
        "tab" => Some(android_keycode::TAB),
        "space" | " " => Some(android_keycode::SPACE),
        "up" | "arrowup" => Some(android_keycode::DPAD_UP),
        "down" | "arrowdown" => Some(android_keycode::DPAD_DOWN),
        "left" | "arrowleft" => Some(android_keycode::DPAD_LEFT),
        "right" | "arrowright" => Some(android_keycode::DPAD_RIGHT),
        "home" => Some(android_keycode::MOVE_HOME),
        "end" => Some(android_keycode::MOVE_END),
        "pageup" => Some(android_keycode::PAGE_UP),
        "pagedown" => Some(android_keycode::PAGE_DOWN),
        "," => Some(android_keycode::COMMA),
        "." => Some(android_keycode::PERIOD),
        "-" => Some(android_keycode::MINUS),
        "=" => Some(android_keycode::EQUALS),
        "[" => Some(android_keycode::LEFT_BRACKET),
        "]" => Some(android_keycode::RIGHT_BRACKET),
        "\\" => Some(android_keycode::BACKSLASH),
        ";" => Some(android_keycode::SEMICOLON),
        "'" => Some(android_keycode::APOSTROPHE),
        "/" => Some(android_keycode::SLASH),
        "`" => Some(android_keycode::GRAVE),
        _ => None,
    }
}

pub fn build_metastate(shift: bool, ctrl: bool, alt: bool, meta: bool) -> u32 {
    let mut state = 0u32;
    if shift {
        state |= android_keycode::META_SHIFT_ON;
    }
    if ctrl {
        state |= android_keycode::META_CTRL_ON;
    }
    if alt {
        state |= android_keycode::META_ALT_ON;
    }
    if meta {
        state |= android_keycode::META_META_ON;
    }
    state
}

pub fn map_canvas_to_device(
    local_x: f32,
    local_y: f32,
    canvas_w: f32,
    canvas_h: f32,
    device_w: u32,
    device_h: u32,
) -> Option<(i32, i32)> {
    if canvas_w <= 0.0 || canvas_h <= 0.0 || device_w == 0 || device_h == 0 {
        return None;
    }

    let video_aspect = device_w as f32 / device_h as f32;
    let canvas_aspect = canvas_w / canvas_h;

    let (render_w, render_h, offset_x, offset_y) = if canvas_aspect > video_aspect {
        let h = canvas_h;
        let w = h * video_aspect;
        (w, h, (canvas_w - w) * 0.5, 0.0)
    } else {
        let w = canvas_w;
        let h = w / video_aspect;
        (w, h, 0.0, (canvas_h - h) * 0.5)
    };

    let rel_x = local_x - offset_x;
    let rel_y = local_y - offset_y;

    if rel_x < 0.0 || rel_y < 0.0 || rel_x > render_w || rel_y > render_h {
        return None;
    }

    let dev_x = ((rel_x / render_w) * device_w as f32)
        .round()
        .clamp(0.0, (device_w - 1) as f32) as i32;
    let dev_y = ((rel_y / render_h) * device_h as f32)
        .round()
        .clamp(0.0, (device_h - 1) as f32) as i32;

    Some((dev_x, dev_y))
}

pub fn map_canvas_to_device_clamped(
    local_x: f32,
    local_y: f32,
    canvas_w: f32,
    canvas_h: f32,
    device_w: u32,
    device_h: u32,
) -> Option<(i32, i32)> {
    if canvas_w <= 0.0 || canvas_h <= 0.0 || device_w == 0 || device_h == 0 {
        return None;
    }

    let video_aspect = device_w as f32 / device_h as f32;
    let canvas_aspect = canvas_w / canvas_h;

    let (render_w, render_h, offset_x, offset_y) = if canvas_aspect > video_aspect {
        let h = canvas_h;
        let w = h * video_aspect;
        (w, h, (canvas_w - w) * 0.5, 0.0)
    } else {
        let w = canvas_w;
        let h = w / video_aspect;
        (w, h, 0.0, (canvas_h - h) * 0.5)
    };

    let rel_x = (local_x - offset_x).clamp(0.0, render_w);
    let rel_y = (local_y - offset_y).clamp(0.0, render_h);

    let dev_x = ((rel_x / render_w) * device_w as f32)
        .round()
        .clamp(0.0, (device_w - 1) as f32) as i32;
    let dev_y = ((rel_y / render_h) * device_h as f32)
        .round()
        .clamp(0.0, (device_h - 1) as f32) as i32;

    Some((dev_x, dev_y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_letterboxed_coordinates_accurately() {
        assert_eq!(map_canvas_to_device(100.0, 400.0, 1000.0, 800.0, 1080, 2400), None);
        let center = map_canvas_to_device(500.0, 400.0, 1000.0, 800.0, 1080, 2400).unwrap();
        assert_eq!(center, (540, 1200));
    }

    #[test]
    fn maps_common_keys() {
        assert_eq!(map_key_name_to_android("a"), Some(29));
        assert_eq!(map_key_name_to_android("enter"), Some(66));
        assert_eq!(map_key_name_to_android("backspace"), Some(67));
    }
}
