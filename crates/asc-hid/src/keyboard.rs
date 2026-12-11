#[derive(Debug, Default, Clone)]
pub struct HidKeyboardState {
    modifiers: u8,
    pressed: [u8; 6],
}

impl HidKeyboardState {
    pub fn key_down(&mut self, usage: u8, shift: bool, ctrl: bool, alt: bool, meta: bool) -> [u8; 8] {
        self.update_modifiers(shift, ctrl, alt, meta);
        if usage != 0 && !self.pressed.contains(&usage) {
            if let Some(slot) = self.pressed.iter_mut().find(|k| **k == 0) {
                *slot = usage;
            }
        }
        self.report()
    }

    pub fn key_up(&mut self, usage: u8, shift: bool, ctrl: bool, alt: bool, meta: bool) -> [u8; 8] {
        self.update_modifiers(shift, ctrl, alt, meta);
        for slot in &mut self.pressed {
            if *slot == usage {
                *slot = 0;
            }
        }
        self.report()
    }

    pub fn release_all(&mut self) -> [u8; 8] {
        self.modifiers = 0;
        self.pressed = [0; 6];
        self.report()
    }

    pub fn report(&self) -> [u8; 8] {
        let mut out = [0u8; 8];
        out[0] = self.modifiers;
        out[2..8].copy_from_slice(&self.pressed);
        out
    }

    fn update_modifiers(&mut self, shift: bool, ctrl: bool, alt: bool, meta: bool) {
        let mut m = 0u8;
        if ctrl {
            m |= 1 << 0; // Left Ctrl
        }
        if shift {
            m |= 1 << 1; // Left Shift
        }
        if alt {
            m |= 1 << 2; // Left Alt
        }
        if meta {
            m |= 1 << 3; // Left GUI
        }
        self.modifiers = m;
    }
}

pub fn map_key_name_to_hid_usage(key: &str) -> Option<u8> {
    let lower = key.to_ascii_lowercase();
    if lower.len() == 1 {
        let b = lower.as_bytes()[0];
        if b.is_ascii_lowercase() {
            return Some(0x04 + (b - b'a'));
        }
        if b.is_ascii_digit() {
            return Some(if b == b'0' { 0x27 } else { 0x1E + (b - b'1') });
        }
    }

    match lower.as_str() {
        "enter" | "return" => Some(0x28),
        "escape" | "esc" => Some(0x29),
        "backspace" => Some(0x2A),
        "tab" => Some(0x2B),
        "space" | " " => Some(0x2C),
        "-" => Some(0x2D),
        "=" => Some(0x2E),
        "[" => Some(0x2F),
        "]" => Some(0x30),
        "\\" => Some(0x31),
        ";" => Some(0x33),
        "'" => Some(0x34),
        "`" => Some(0x35),
        "," => Some(0x36),
        "." => Some(0x37),
        "/" => Some(0x38),
        "f1" => Some(0x3A),
        "f2" => Some(0x3B),
        "f3" => Some(0x3C),
        "f4" => Some(0x3D),
        "f5" => Some(0x3E),
        "f6" => Some(0x3F),
        "f7" => Some(0x40),
        "f8" => Some(0x41),
        "f9" => Some(0x42),
        "f10" => Some(0x43),
        "f11" => Some(0x44),
        "f12" => Some(0x45),
        "home" => Some(0x4A),
        "pageup" => Some(0x4B),
        "delete" => Some(0x4C),
        "end" => Some(0x4D),
        "pagedown" => Some(0x4E),
        "right" | "arrowright" => Some(0x4F),
        "left" | "arrowleft" => Some(0x50),
        "down" | "arrowdown" => Some(0x51),
        "up" | "arrowup" => Some(0x52),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_hid_keyboard_press_and_release() {
        let mut kb = HidKeyboardState::default();
        let usage = map_key_name_to_hid_usage("a").unwrap();
        let down = kb.key_down(usage, true, false, false, false);
        assert_eq!(down, [0x02, 0x00, 0x04, 0, 0, 0, 0, 0]);
        let up = kb.key_up(usage, false, false, false, false);
        assert_eq!(up, [0, 0, 0, 0, 0, 0, 0, 0]);
    }
}
