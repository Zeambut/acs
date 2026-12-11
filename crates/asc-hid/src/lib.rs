pub mod descriptors;
pub mod gamepad;
pub mod keyboard;
pub mod mouse;

pub use descriptors::{
    GAMEPAD_REPORT_DESC, KEYBOARD_REPORT_DESC, MOUSE_REPORT_DESC, UHID_ID_GAMEPAD,
    UHID_ID_KEYBOARD, UHID_ID_MOUSE,
};
pub use gamepad::{GamepadState, SdlGamepadPoller, sdl_canonical_to_hid_report};
pub use keyboard::{HidKeyboardState, map_key_name_to_hid_usage};
pub use mouse::HidMouseState;
