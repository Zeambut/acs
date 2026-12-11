#[derive(Debug, Default, Clone)]
pub struct HidMouseState {
    buttons: u8,
}

impl HidMouseState {
    pub const BTN_LEFT: u8 = 1 << 0;
    pub const BTN_RIGHT: u8 = 1 << 1;
    pub const BTN_MIDDLE: u8 = 1 << 2;

    pub fn set_button(&mut self, mask: u8, pressed: bool) -> [u8; 5] {
        if pressed {
            self.buttons |= mask;
        } else {
            self.buttons &= !mask;
        }
        [self.buttons, 0, 0, 0, 0]
    }

    pub fn move_rel(&self, dx: i32, dy: i32) -> [u8; 5] {
        [
            self.buttons,
            dx.clamp(-127, 127) as i8 as u8,
            dy.clamp(-127, 127) as i8 as u8,
            0,
            0,
        ]
    }

    pub fn scroll(&self, hwheel: i32, vwheel: i32) -> [u8; 5] {
        [
            self.buttons,
            0,
            0,
            vwheel.clamp(-127, 127) as i8 as u8,
            hwheel.clamp(-127, 127) as i8 as u8,
        ]
    }
}
