use std::collections::{HashMap, HashSet};

use asc_protocol::{AndroidMotionAction, ControlMessage};

use crate::profile::{
    normalize_key_name, BindingKind, GamepadButton, InputTrigger, KeymapProfile, TouchBinding,
};

#[derive(Debug, Clone, Default)]
pub struct GamepadSnapshot {
    pub buttons: HashSet<GamepadButton>,
    pub lx: f32,
    pub ly: f32,
    pub rx: f32,
    pub ry: f32,
    pub lt: f32,
    pub rt: f32,
}

impl GamepadSnapshot {
    pub fn is_pressed(&self, btn: GamepadButton) -> bool {
        match btn {
            GamepadButton::LT => self.lt > 0.35 || self.buttons.contains(&btn),
            GamepadButton::RT => self.rt > 0.35 || self.buttons.contains(&btn),
            _ => self.buttons.contains(&btn),
        }
    }
}

pub struct KeymapEngine {
    profile: KeymapProfile,
    active_pointers: HashMap<u32, (i32, i32)>,
    wasd_keys: [bool; 4], // [W, A, S, D]
}

impl KeymapEngine {
    pub fn new(profile: KeymapProfile) -> Self {
        Self {
            profile,
            active_pointers: HashMap::new(),
            wasd_keys: [false; 4],
        }
    }

    pub fn profile(&self) -> &KeymapProfile {
        &self.profile
    }

    pub fn set_profile(&mut self, profile: KeymapProfile) {
        self.profile = profile;
        self.active_pointers.clear();
        self.wasd_keys = [false; 4];
    }

    pub fn release_all(&mut self, dev_w: u16, dev_h: u16) -> Vec<ControlMessage> {
        let mut msgs = Vec::new();
        for (id, (x, y)) in self.active_pointers.drain() {
            msgs.push(make_touch(
                AndroidMotionAction::Up,
                pointer_id_for(id),
                x,
                y,
                dev_w,
                dev_h,
            ));
        }
        self.wasd_keys = [false; 4];
        msgs
    }

    pub fn process_gamepad(
        &mut self,
        snap: &GamepadSnapshot,
        dev_w: u16,
        dev_h: u16,
    ) -> Vec<ControlMessage> {
        if dev_w == 0 || dev_h == 0 {
            return Vec::new();
        }
        let mut msgs = Vec::new();
        let bindings: Vec<TouchBinding> = self.profile.bindings.clone();

        for b in &bindings {
            match (&b.trigger, b.kind) {
                (InputTrigger::GamepadButton(btn), BindingKind::Tap) => {
                    let pressed = snap.is_pressed(*btn);
                    self.update_tap(b.id, b.x, b.y, pressed, dev_w, dev_h, &mut msgs);
                }
                (
                    InputTrigger::GamepadLeftStick | InputTrigger::LeftStickAndWasd,
                    BindingKind::Joystick { radius },
                ) => {
                    let wasd_held = self.wasd_keys.iter().any(|&k| k);
                    if !wasd_held || b.trigger == InputTrigger::GamepadLeftStick {
                        self.update_stick(
                            b.id, b.x, b.y, radius, snap.lx, -snap.ly, dev_w, dev_h, &mut msgs,
                        );
                    }
                }
                (InputTrigger::GamepadRightStick, BindingKind::LookStick { radius, sensitivity }) => {
                    let dx = (snap.rx * sensitivity).clamp(-1.0, 1.0);
                    let dy = (-snap.ry * sensitivity).clamp(-1.0, 1.0);
                    self.update_stick(b.id, b.x, b.y, radius, dx, dy, dev_w, dev_h, &mut msgs);
                }
                (InputTrigger::GamepadRightStick, BindingKind::Joystick { radius }) => {
                    self.update_stick(b.id, b.x, b.y, radius, snap.rx, -snap.ry, dev_w, dev_h, &mut msgs);
                }
                _ => {}
            }
        }

        msgs
    }

    pub fn process_key(
        &mut self,
        key: &str,
        down: bool,
        dev_w: u16,
        dev_h: u16,
    ) -> (bool, Vec<ControlMessage>) {
        if dev_w == 0 || dev_h == 0 {
            return (false, Vec::new());
        }
        let lower = normalize_key_name(key);
        let mut consumed = false;
        let mut msgs = Vec::new();
        let bindings: Vec<TouchBinding> = self.profile.bindings.clone();

        let wasd_idx = match lower.as_str() {
            "w" => Some(0),
            "a" => Some(1),
            "s" => Some(2),
            "d" => Some(3),
            _ => None,
        };
        if let Some(idx) = wasd_idx {
            let has_wasd = bindings.iter().any(|b| {
                matches!(
                    b.trigger,
                    InputTrigger::WasdStick | InputTrigger::LeftStickAndWasd
                )
            });
            if has_wasd {
                consumed = true;
                self.wasd_keys[idx] = down;
                let mut vx = 0.0f32;
                let mut vy = 0.0f32;
                if self.wasd_keys[0] {
                    vy -= 1.0;
                }
                if self.wasd_keys[2] {
                    vy += 1.0;
                }
                if self.wasd_keys[1] {
                    vx -= 1.0;
                }
                if self.wasd_keys[3] {
                    vx += 1.0;
                }
                let len = (vx * vx + vy * vy).sqrt();
                if len > 1.0 {
                    vx /= len;
                    vy /= len;
                }
                for b in &bindings {
                    if matches!(
                        b.trigger,
                        InputTrigger::WasdStick | InputTrigger::LeftStickAndWasd
                    ) {
                        if let BindingKind::Joystick { radius } = b.kind {
                            self.update_stick(
                                b.id, b.x, b.y, radius, vx, vy, dev_w, dev_h, &mut msgs,
                            );
                        }
                    }
                }
            }
        }

        for b in &bindings {
            if let InputTrigger::Key(ref bound_key) = b.trigger {
                if normalize_key_name(bound_key) == lower {
                    consumed = true;
                    self.update_tap(b.id, b.x, b.y, down, dev_w, dev_h, &mut msgs);
                }
            }
        }

        (consumed, msgs)
    }

    #[allow(clippy::too_many_arguments)]
    fn update_tap(
        &mut self,
        id: u32,
        nx: f32,
        ny: f32,
        pressed: bool,
        dev_w: u16,
        dev_h: u16,
        msgs: &mut Vec<ControlMessage>,
    ) {
        let was_active = self.active_pointers.contains_key(&id);
        let px = to_pixel(nx, dev_w);
        let py = to_pixel(ny, dev_h);

        if pressed && !was_active {
            self.active_pointers.insert(id, (px, py));
            msgs.push(make_touch(
                AndroidMotionAction::Down,
                pointer_id_for(id),
                px,
                py,
                dev_w,
                dev_h,
            ));
        } else if !pressed && was_active {
            let (lx, ly) = self.active_pointers.remove(&id).unwrap_or((px, py));
            msgs.push(make_touch(
                AndroidMotionAction::Up,
                pointer_id_for(id),
                lx,
                ly,
                dev_w,
                dev_h,
            ));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn update_stick(
        &mut self,
        id: u32,
        cx: f32,
        cy: f32,
        radius: f32,
        dx: f32,
        dy: f32,
        dev_w: u16,
        dev_h: u16,
        msgs: &mut Vec<ControlMessage>,
    ) {
        let mag = (dx * dx + dy * dy).sqrt();
        let active = mag > 0.12;
        let center_x = to_pixel(cx, dev_w);
        let center_y = to_pixel(cy, dev_h);
        let min_dim = (dev_w.min(dev_h) as f32).max(1.0);
        let r_px = radius * min_dim;
        let target_x = ((center_x as f32) + dx * r_px)
            .round()
            .clamp(0.0, (dev_w - 1) as f32) as i32;
        let target_y = ((center_y as f32) + dy * r_px)
            .round()
            .clamp(0.0, (dev_h - 1) as f32) as i32;

        match (active, self.active_pointers.get(&id).copied()) {
            (true, None) => {
                msgs.push(make_touch(
                    AndroidMotionAction::Down,
                    pointer_id_for(id),
                    center_x,
                    center_y,
                    dev_w,
                    dev_h,
                ));
                msgs.push(make_touch(
                    AndroidMotionAction::Move,
                    pointer_id_for(id),
                    target_x,
                    target_y,
                    dev_w,
                    dev_h,
                ));
                self.active_pointers.insert(id, (target_x, target_y));
            }
            (true, Some((prev_x, prev_y))) => {
                if (target_x - prev_x).abs() >= 2 || (target_y - prev_y).abs() >= 2 {
                    msgs.push(make_touch(
                        AndroidMotionAction::Move,
                        pointer_id_for(id),
                        target_x,
                        target_y,
                        dev_w,
                        dev_h,
                    ));
                    self.active_pointers.insert(id, (target_x, target_y));
                }
            }
            (false, Some((prev_x, prev_y))) => {
                self.active_pointers.remove(&id);
                msgs.push(make_touch(
                    AndroidMotionAction::Up,
                    pointer_id_for(id),
                    prev_x,
                    prev_y,
                    dev_w,
                    dev_h,
                ));
            }
            (false, None) => {}
        }
    }
}

fn pointer_id_for(binding_id: u32) -> u64 {
    10 + binding_id as u64
}

fn to_pixel(norm: f32, dim: u16) -> i32 {
    (norm.clamp(0.0, 1.0) * (dim.saturating_sub(1) as f32)).round() as i32
}

fn make_touch(
    action: AndroidMotionAction,
    pointer_id: u64,
    x: i32,
    y: i32,
    screen_width: u16,
    screen_height: u16,
) -> ControlMessage {
    ControlMessage::InjectTouch {
        action,
        pointer_id,
        x,
        y,
        screen_width,
        screen_height,
        pressure: if action == AndroidMotionAction::Up {
            0.0
        } else {
            1.0
        },
        action_button: 0,
        buttons: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_gamepad_button_and_joystick_to_multitouch() {
        let mut engine = KeymapEngine::new(KeymapProfile::preset_pubg());
        let mut snap = GamepadSnapshot::default();
        snap.rt = 1.0; // Fire button
        snap.lx = 1.0; // Move right

        let msgs = engine.process_gamepad(&snap, 1280, 568);
        assert_eq!(msgs.len(), 3);

        let release = engine.process_gamepad(&GamepadSnapshot::default(), 1280, 568);
        assert_eq!(release.len(), 2);
    }

    #[test]
    fn roundtrips_profile_json() {
        let p = KeymapProfile::preset_mlbb();
        let json = serde_json::to_string(&p).unwrap();
        let parsed: KeymapProfile = serde_json::from_str(&json).unwrap();
        assert_eq!(p, parsed);
    }
}
