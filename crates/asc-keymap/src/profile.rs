use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GamepadButton {
    South, // A / Cross
    East,  // B / Circle
    West,  // X / Square
    North, // Y / Triangle
    LB,
    RB,
    LT,
    RT,
    Select,
    Start,
    L3,
    R3,
    DPadUp,
    DPadDown,
    DPadLeft,
    DPadRight,
}

impl GamepadButton {
    pub fn short_label(self) -> &'static str {
        match self {
            Self::South => "A",
            Self::East => "B",
            Self::West => "X",
            Self::North => "Y",
            Self::LB => "LB",
            Self::RB => "RB",
            Self::LT => "LT",
            Self::RT => "RT",
            Self::Select => "SEL",
            Self::Start => "STA",
            Self::L3 => "L3",
            Self::R3 => "R3",
            Self::DPadUp => "UP",
            Self::DPadDown => "DN",
            Self::DPadLeft => "LF",
            Self::DPadRight => "RT",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputTrigger {
    GamepadButton(GamepadButton),
    GamepadLeftStick,
    GamepadRightStick,
    Key(String),
    WasdStick,
    LeftStickAndWasd,
}

pub fn normalize_key_name(key: &str) -> String {
    match key.trim().to_ascii_lowercase().as_str() {
        "" | " " | "space" | "spacebar" => "space".to_string(),
        "return" | "enter" => "enter".to_string(),
        "escape" | "esc" => "esc".to_string(),
        "arrowup" | "up" => "up".to_string(),
        "arrowdown" | "down" => "down".to_string(),
        "arrowleft" | "left" => "left".to_string(),
        "arrowright" | "right" => "right".to_string(),
        other => other.to_string(),
    }
}

impl InputTrigger {
    pub fn badge(&self) -> String {
        match self {
            Self::GamepadButton(b) => b.short_label().to_string(),
            Self::GamepadLeftStick => "LS".to_string(),
            Self::GamepadRightStick => "RS".to_string(),
            Self::Key(k) => match normalize_key_name(k).as_str() {
                "space" => "SPC".to_string(),
                "shift" => "SHF".to_string(),
                "control" | "ctrl" => "CTL".to_string(),
                "tab" => "TAB".to_string(),
                "enter" => "ENT".to_string(),
                "backspace" => "BSP".to_string(),
                "up" => "UP".to_string(),
                "down" => "DN".to_string(),
                "left" => "LF".to_string(),
                "right" => "RT".to_string(),
                other => other.to_ascii_uppercase(),
            },
            Self::WasdStick => "WASD".to_string(),
            Self::LeftStickAndWasd => "WASD".to_string(),
        }
    }

    pub fn display_name(&self) -> String {
        match self {
            Self::GamepadButton(b) => format!("Gamepad {}", b.short_label()),
            Self::GamepadLeftStick => "Gamepad L-Stick".to_string(),
            Self::GamepadRightStick => "Gamepad R-Stick".to_string(),
            Self::Key(k) => match normalize_key_name(k).as_str() {
                "space" => "Keyboard SPACE".to_string(),
                other => format!("Keyboard {}", other.to_ascii_uppercase()),
            },
            Self::WasdStick => "Keyboard WASD".to_string(),
            Self::LeftStickAndWasd => "WASD + L-Stick".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum BindingKind {
    Tap,
    Joystick { radius: f32 },
    LookStick { radius: f32, sensitivity: f32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TouchBinding {
    pub id: u32,
    pub label: String,
    pub trigger: InputTrigger,
    pub kind: BindingKind,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeymapProfile {
    pub name: String,
    pub bindings: Vec<TouchBinding>,
}

impl Default for KeymapProfile {
    fn default() -> Self {
        Self::preset_pubg()
    }
}

impl KeymapProfile {
    pub fn preset_empty() -> Self {
        Self {
            name: "Custom".into(),
            bindings: Vec::new(),
        }
    }

    pub fn preset_pubg() -> Self {
        Self {
            name: "PUBG Mobile".into(),
            bindings: vec![
                TouchBinding {
                    id: 1,
                    label: "Move".into(),
                    trigger: InputTrigger::LeftStickAndWasd,
                    kind: BindingKind::Joystick { radius: 0.11 },
                    x: 0.16,
                    y: 0.72,
                },
                TouchBinding {
                    id: 2,
                    label: "Aim".into(),
                    trigger: InputTrigger::GamepadRightStick,
                    kind: BindingKind::LookStick {
                        radius: 0.13,
                        sensitivity: 1.0,
                    },
                    x: 0.66,
                    y: 0.48,
                },
                TouchBinding {
                    id: 3,
                    label: "Fire".into(),
                    trigger: InputTrigger::GamepadButton(GamepadButton::RT),
                    kind: BindingKind::Tap,
                    x: 0.85,
                    y: 0.74,
                },
                TouchBinding {
                    id: 4,
                    label: "Scope".into(),
                    trigger: InputTrigger::GamepadButton(GamepadButton::LT),
                    kind: BindingKind::Tap,
                    x: 0.92,
                    y: 0.48,
                },
                TouchBinding {
                    id: 5,
                    label: "Jump".into(),
                    trigger: InputTrigger::Key("space".into()),
                    kind: BindingKind::Tap,
                    x: 0.93,
                    y: 0.64,
                },
                TouchBinding {
                    id: 6,
                    label: "Crouch".into(),
                    trigger: InputTrigger::Key("c".into()),
                    kind: BindingKind::Tap,
                    x: 0.85,
                    y: 0.89,
                },
                TouchBinding {
                    id: 7,
                    label: "Reload".into(),
                    trigger: InputTrigger::Key("r".into()),
                    kind: BindingKind::Tap,
                    x: 0.76,
                    y: 0.88,
                },
                TouchBinding {
                    id: 8,
                    label: "Weapon".into(),
                    trigger: InputTrigger::Key("1".into()),
                    kind: BindingKind::Tap,
                    x: 0.50,
                    y: 0.88,
                },
                TouchBinding {
                    id: 9,
                    label: "Lean L".into(),
                    trigger: InputTrigger::Key("q".into()),
                    kind: BindingKind::Tap,
                    x: 0.20,
                    y: 0.42,
                },
                TouchBinding {
                    id: 10,
                    label: "Lean R".into(),
                    trigger: InputTrigger::Key("e".into()),
                    kind: BindingKind::Tap,
                    x: 0.28,
                    y: 0.42,
                },
            ],
        }
    }

    pub fn preset_mlbb() -> Self {
        Self {
            name: "Mobile Legends".into(),
            bindings: vec![
                TouchBinding {
                    id: 1,
                    label: "Move".into(),
                    trigger: InputTrigger::LeftStickAndWasd,
                    kind: BindingKind::Joystick { radius: 0.11 },
                    x: 0.15,
                    y: 0.76,
                },
                TouchBinding {
                    id: 2,
                    label: "Attack".into(),
                    trigger: InputTrigger::Key("space".into()),
                    kind: BindingKind::Tap,
                    x: 0.89,
                    y: 0.82,
                },
                TouchBinding {
                    id: 3,
                    label: "Skill 1".into(),
                    trigger: InputTrigger::Key("1".into()),
                    kind: BindingKind::Tap,
                    x: 0.76,
                    y: 0.86,
                },
                TouchBinding {
                    id: 4,
                    label: "Skill 2".into(),
                    trigger: InputTrigger::Key("2".into()),
                    kind: BindingKind::Tap,
                    x: 0.79,
                    y: 0.67,
                },
                TouchBinding {
                    id: 5,
                    label: "Ult".into(),
                    trigger: InputTrigger::Key("3".into()),
                    kind: BindingKind::Tap,
                    x: 0.89,
                    y: 0.56,
                },
                TouchBinding {
                    id: 6,
                    label: "Spell".into(),
                    trigger: InputTrigger::Key("f".into()),
                    kind: BindingKind::Tap,
                    x: 0.68,
                    y: 0.86,
                },
                TouchBinding {
                    id: 7,
                    label: "Recall".into(),
                    trigger: InputTrigger::Key("b".into()),
                    kind: BindingKind::Tap,
                    x: 0.57,
                    y: 0.88,
                },
            ],
        }
    }

    pub fn next_id(&self) -> u32 {
        self.bindings.iter().map(|b| b.id).max().unwrap_or(0) + 1
    }

    pub fn save_to_file(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        fs::write(path, json)
    }

    pub fn load_from_file(path: &Path) -> std::io::Result<Self> {
        let raw = fs::read_to_string(path)?;
        serde_json::from_str(&raw)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }
}

pub fn default_profile_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join("asc_keymap.json");
        }
    }
    PathBuf::from("asc_keymap.json")
}
