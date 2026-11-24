//! The window's keys and mouse buttons as the game's bindings name them.

use oni_config::Key;
use winit::event::MouseButton;
use winit::keyboard::KeyCode;

/// Maps a `winit` physical key to the portable `oni_config::Key` the bindings
/// are keyed on (variant names mirror `winit`'s). Unmapped keys return `None`.
/// Maps a winit mouse button to the portable config identifier.
pub(super) fn to_config_mouse(b: MouseButton) -> Option<oni_config::MouseButton> {
    match b {
        MouseButton::Left => Some(oni_config::MouseButton::Left),
        MouseButton::Right => Some(oni_config::MouseButton::Right),
        MouseButton::Middle => Some(oni_config::MouseButton::Middle),
        _ => None,
    }
}

pub(super) fn to_config_key(code: KeyCode) -> Option<Key> {
    use oni_config::Key as K;
    Some(match code {
        KeyCode::KeyA => K::KeyA,
        KeyCode::KeyB => K::KeyB,
        KeyCode::KeyC => K::KeyC,
        KeyCode::KeyD => K::KeyD,
        KeyCode::KeyE => K::KeyE,
        KeyCode::KeyF => K::KeyF,
        KeyCode::KeyG => K::KeyG,
        KeyCode::KeyH => K::KeyH,
        KeyCode::KeyI => K::KeyI,
        KeyCode::KeyJ => K::KeyJ,
        KeyCode::KeyK => K::KeyK,
        KeyCode::KeyL => K::KeyL,
        KeyCode::KeyM => K::KeyM,
        KeyCode::KeyN => K::KeyN,
        KeyCode::KeyO => K::KeyO,
        KeyCode::KeyP => K::KeyP,
        KeyCode::KeyQ => K::KeyQ,
        KeyCode::KeyR => K::KeyR,
        KeyCode::KeyS => K::KeyS,
        KeyCode::KeyT => K::KeyT,
        KeyCode::KeyU => K::KeyU,
        KeyCode::KeyV => K::KeyV,
        KeyCode::KeyW => K::KeyW,
        KeyCode::KeyX => K::KeyX,
        KeyCode::KeyY => K::KeyY,
        KeyCode::KeyZ => K::KeyZ,
        KeyCode::Space => K::Space,
        KeyCode::Enter => K::Enter,
        KeyCode::Semicolon => K::Semicolon,
        KeyCode::Quote => K::Quote,
        KeyCode::BracketLeft => K::BracketLeft,
        KeyCode::Comma => K::Comma,
        KeyCode::Backslash => K::Backslash,
        KeyCode::F13 => K::F13,
        KeyCode::Escape => K::Escape,
        KeyCode::Tab => K::Tab,
        KeyCode::CapsLock => K::CapsLock,
        KeyCode::ShiftLeft => K::ShiftLeft,
        KeyCode::ShiftRight => K::ShiftRight,
        KeyCode::ControlLeft => K::ControlLeft,
        KeyCode::ControlRight => K::ControlRight,
        KeyCode::AltLeft => K::AltLeft,
        KeyCode::AltRight => K::AltRight,
        KeyCode::F1 => K::F1,
        _ => return None,
    })
}
