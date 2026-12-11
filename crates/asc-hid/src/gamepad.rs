use std::collections::{HashMap, HashSet};

use asc_keymap::{GamepadButton as KmButton, GamepadSnapshot};
use gilrs::{Axis, Button, EventType, Gamepad, GamepadId, Gilrs, GilrsBuilder};
use tracing::{info, warn};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GamepadState {
    pub controller_index: u32,
    pub name: String,
    pub report: [u8; 9],
}

impl Default for GamepadState {
    fn default() -> Self {
        Self {
            controller_index: 0,
            name: String::new(),
            report: [0, 0, 8, 0, 0, 0, 0, 0, 0], // Hat = 8 (neutral)
        }
    }
}

pub struct SdlGamepadPoller {
    gilrs: Option<Gilrs>,
    last_reports: HashMap<GamepadId, [u8; 9]>,
}

impl Default for SdlGamepadPoller {
    fn default() -> Self {
        Self::new()
    }
}

impl SdlGamepadPoller {
    pub fn new() -> Self {
        let mut builder = GilrsBuilder::new()
            .with_default_filters(true)
            .add_env_mappings(true);

        if let Some(custom_db) = load_optional_gamecontrollerdb() {
            builder = builder.add_mappings(&custom_db);
        }

        let gilrs = match builder.build() {
            Ok(g) => {
                info!("SDL2 GameControllerDB gamepad backend (gilrs) initialized");
                Some(g)
            }
            Err(err) => {
                warn!("Failed to initialize gilrs gamepad backend: {err}");
                None
            }
        };

        Self {
            gilrs,
            last_reports: HashMap::new(),
        }
    }

    pub fn connected_count(&self) -> usize {
        self.gilrs
            .as_ref()
            .map(|g| g.gamepads().filter(|(_, gp)| gp.is_connected()).count())
            .unwrap_or(0)
    }

    pub fn connected_names(&self) -> Vec<String> {
        self.gilrs
            .as_ref()
            .map(|g| {
                g.gamepads()
                    .filter(|(_, gp)| gp.is_connected())
                    .map(|(_, gp)| gp.name().to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn poll(&mut self) -> Vec<GamepadState> {
        let Some(ref mut gilrs) = self.gilrs else {
            return Vec::new();
        };

        let mut disconnected = Vec::new();
        while let Some(ev) = gilrs.next_event() {
            if matches!(ev.event, EventType::Disconnected) {
                disconnected.push(ev.id);
            }
        }
        for id in disconnected {
            self.last_reports.remove(&id);
        }

        let mut updates = Vec::new();
        for (idx, (id, gp)) in gilrs
            .gamepads()
            .filter(|(_, gp)| gp.is_connected())
            .enumerate()
        {
            let report = gilrs_gamepad_to_hid_report(&gp);
            let changed = self
                .last_reports
                .get(&id)
                .map(|prev| *prev != report)
                .unwrap_or(true);
            if changed {
                self.last_reports.insert(id, report);
                updates.push(GamepadState {
                    controller_index: idx as u32,
                    name: gp.name().to_string(),
                    report,
                });
            }
        }
        updates
    }

    pub fn poll_snapshot(&mut self) -> Option<GamepadSnapshot> {
        let Some(ref mut gilrs) = self.gilrs else {
            return None;
        };
        while let Some(_ev) = gilrs.next_event() {}

        let mut any = false;
        let mut snap = GamepadSnapshot::default();
        for (_, gp) in gilrs.gamepads().filter(|(_, gp)| gp.is_connected()) {
            any = true;
            let pairs = [
                (Button::South, KmButton::South),
                (Button::East, KmButton::East),
                (Button::West, KmButton::West),
                (Button::North, KmButton::North),
                (Button::LeftTrigger, KmButton::LB),
                (Button::RightTrigger, KmButton::RB),
                (Button::LeftTrigger2, KmButton::LT),
                (Button::RightTrigger2, KmButton::RT),
                (Button::Select, KmButton::Select),
                (Button::Start, KmButton::Start),
                (Button::LeftThumb, KmButton::L3),
                (Button::RightThumb, KmButton::R3),
                (Button::DPadUp, KmButton::DPadUp),
                (Button::DPadDown, KmButton::DPadDown),
                (Button::DPadLeft, KmButton::DPadLeft),
                (Button::DPadRight, KmButton::DPadRight),
            ];
            let mut set: HashSet<KmButton> = HashSet::new();
            for (g_btn, k_btn) in pairs {
                if gp.is_pressed(g_btn) {
                    set.insert(k_btn);
                }
            }
            snap.buttons.extend(set);
            snap.lx = gp.value(Axis::LeftStickX);
            snap.ly = gp.value(Axis::LeftStickY);
            snap.rx = gp.value(Axis::RightStickX);
            snap.ry = gp.value(Axis::RightStickY);
            snap.lt = gp
                .button_data(Button::LeftTrigger2)
                .map(|d| d.value())
                .unwrap_or_else(|| if gp.is_pressed(Button::LeftTrigger2) { 1.0 } else { 0.0 });
            snap.rt = gp
                .button_data(Button::RightTrigger2)
                .map(|d| d.value())
                .unwrap_or_else(|| if gp.is_pressed(Button::RightTrigger2) { 1.0 } else { 0.0 });
            break; // primary connected controller
        }

        if any { Some(snap) } else { None }
    }
}

fn gilrs_gamepad_to_hid_report(gp: &Gamepad<'_>) -> [u8; 9] {
    let lx = gp.value(Axis::LeftStickX);
    let ly = gp.value(Axis::LeftStickY);
    let rx = gp.value(Axis::RightStickX);
    let ry = gp.value(Axis::RightStickY);

    let lt = gp
        .button_data(Button::LeftTrigger2)
        .map(|d| d.value())
        .unwrap_or_else(|| if gp.is_pressed(Button::LeftTrigger2) { 1.0 } else { 0.0 });
    let rt = gp
        .button_data(Button::RightTrigger2)
        .map(|d| d.value())
        .unwrap_or_else(|| if gp.is_pressed(Button::RightTrigger2) { 1.0 } else { 0.0 });

    sdl_canonical_to_hid_report(
        gp.is_pressed(Button::South),
        gp.is_pressed(Button::East),
        gp.is_pressed(Button::West),
        gp.is_pressed(Button::North),
        gp.is_pressed(Button::LeftTrigger),
        gp.is_pressed(Button::RightTrigger),
        gp.is_pressed(Button::Select),
        gp.is_pressed(Button::Start),
        gp.is_pressed(Button::Mode),
        gp.is_pressed(Button::LeftThumb),
        gp.is_pressed(Button::RightThumb),
        gp.is_pressed(Button::DPadUp),
        gp.is_pressed(Button::DPadDown),
        gp.is_pressed(Button::DPadLeft),
        gp.is_pressed(Button::DPadRight),
        lx,
        ly,
        rx,
        ry,
        lt,
        rt,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn sdl_canonical_to_hid_report(
    south: bool,
    east: bool,
    west: bool,
    north: bool,
    lb: bool,
    rb: bool,
    select: bool,
    start: bool,
    mode: bool,
    l_thumb: bool,
    r_thumb: bool,
    dpad_up: bool,
    dpad_down: bool,
    dpad_left: bool,
    dpad_right: bool,
    lx: f32,
    ly: f32,
    rx: f32,
    ry: f32,
    lt: f32,
    rt: f32,
) -> [u8; 9] {
    let mut btns: u16 = 0;
    if south { btns |= 1 << 0; }   // A / Cross
    if east { btns |= 1 << 1; }    // B / Circle
    if west { btns |= 1 << 3; }    // X / Square
    if north { btns |= 1 << 4; }   // Y / Triangle
    if lb { btns |= 1 << 6; }      // L1 / LB
    if rb { btns |= 1 << 7; }      // R1 / RB
    if select { btns |= 1 << 10; } // Back / Share / Select
    if start { btns |= 1 << 11; }  // Start / Options
    if mode { btns |= 1 << 12; }   // Guide / PS / Home
    if l_thumb { btns |= 1 << 13; }
    if r_thumb { btns |= 1 << 14; }

    let hat: u8 = match (dpad_up, dpad_right, dpad_down, dpad_left) {
        (true, false, false, false) => 0,
        (true, true, false, false) => 1,
        (false, true, false, false) => 2,
        (false, true, true, false) => 3,
        (false, false, true, false) => 4,
        (false, false, true, true) => 5,
        (false, false, false, true) => 6,
        (true, false, false, true) => 7,
        _ => 8, // Neutral
    };

    let scale_axis = |v: f32| -> u8 {
        if v.abs() < 0.08 {
            0
        } else {
            (v.clamp(-1.0, 1.0) * 127.0).round() as i8 as u8
        }
    };

    let scale_axis_inv_y = |v: f32| -> u8 { scale_axis(-v) };
    let scale_trigger = |v: f32| -> u8 { (v.clamp(0.0, 1.0) * 255.0).round() as u8 };

    [
        (btns & 0xFF) as u8,
        (btns >> 8) as u8,
        hat,
        scale_axis(lx),
        scale_axis_inv_y(ly),
        scale_axis(rx),
        scale_axis_inv_y(ry),
        scale_trigger(lt),
        scale_trigger(rt),
    ]
}

fn load_optional_gamecontrollerdb() -> Option<String> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join("gamecontrollerdb.txt");
            if let Ok(s) = std::fs::read_to_string(p) {
                return Some(s);
            }
        }
    }
    std::fs::read_to_string("gamecontrollerdb.txt").ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_sdl2_canonical_gamepad_to_hid_report() {
        let rep = sdl_canonical_to_hid_report(
            true, false, false, true, // South (A) + North (Y)
            false, true,              // RB
            false, false, false, false, false,
            true, false, false, false, // D-Pad Up
            -1.0, 1.0, 0.5, -0.5,
            0.0, 1.0,
        );
        assert_eq!(rep[0] & (1 << 0), 1);         // South/A
        assert_eq!(rep[0] & (1 << 4), 1 << 4);    // North/Y
        assert_eq!(rep[0] & (1 << 7), 1 << 7);    // RB
        assert_eq!(rep[2], 0);                    // Hat Up
        assert_eq!(rep[3] as i8, -127);           // LX left
        assert_eq!(rep[4] as i8, -127);           // LY up -> inverted to -127
        assert_eq!(rep[8], 255);                  // RT full
    }
}
