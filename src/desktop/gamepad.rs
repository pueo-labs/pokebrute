//! Gamepad input polled on the supervisor thread. Buttons use positional
//! Nintendo layout: the east face button is A and the south face button is B.

use gilrs::{Axis, Button, Gilrs};
use pokebrute::Result;

pub const A: u8 = 1;
pub const B: u8 = 2;
pub const SELECT: u8 = 4;
pub const START: u8 = 8;
pub const RIGHT: u8 = 16;
pub const LEFT: u8 = 32;
pub const UP: u8 = 64;
pub const DOWN: u8 = 128;
const STICK_THRESHOLD: f32 = 0.5;

/// Trait for gamepad polling, allowing synthetic tests to inject controller events.
pub trait GamepadBackend: Send {
    /// Current Game Boy key mask across connected pads and the number connected.
    fn poll(&mut self) -> (u8, usize);
}

pub struct Pads {
    gilrs: Option<Gilrs>,
}

impl GamepadBackend for Pads {
    fn poll(&mut self) -> (u8, usize) {
        self.poll()
    }
}

#[cfg(test)]
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

/// Stand-in gamepad backend for synthetic tests.
#[cfg(test)]
#[derive(Debug, Clone)]
pub struct TestPad {
    pub keys: Arc<AtomicU8>,
    pub connected: usize,
    pub polls: usize,
}

#[cfg(test)]
impl TestPad {
    pub fn new() -> (Self, Arc<AtomicU8>) {
        let keys = Arc::new(AtomicU8::new(0));
        (
            Self {
                keys: Arc::clone(&keys),
                connected: 1,
                polls: 0,
            },
            keys,
        )
    }
}

#[cfg(test)]
impl GamepadBackend for TestPad {
    fn poll(&mut self) -> (u8, usize) {
        self.polls += 1;
        (self.keys.load(Ordering::Relaxed), self.connected)
    }
}

/// Initialise gilrs and return the connected gamepad names.
pub fn list_names() -> Result<Vec<String>> {
    let mut gilrs = Gilrs::new().map_err(|error| format!("Gamepad backend: {error}"))?;
    while gilrs.next_event().is_some() {}
    Ok(gilrs
        .gamepads()
        .map(|(_, pad)| pad.name().to_owned())
        .collect())
}

impl Pads {
    /// Gamepad support is optional; initialization failure disables it.
    pub fn new() -> Self {
        Self {
            gilrs: Gilrs::new().ok(),
        }
    }

    /// Current Game Boy key mask across connected pads and the number connected.
    pub fn poll(&mut self) -> (u8, usize) {
        let Some(gilrs) = self.gilrs.as_mut() else {
            return (0, 0);
        };
        while gilrs.next_event().is_some() {}
        let mut keys = 0;
        let mut connected = 0;
        for (_, pad) in gilrs.gamepads() {
            connected += 1;
            for (button, key) in [
                (Button::East, A),
                (Button::South, B),
                (Button::Select, SELECT),
                (Button::Start, START),
                (Button::DPadRight, RIGHT),
                (Button::DPadLeft, LEFT),
                (Button::DPadUp, UP),
                (Button::DPadDown, DOWN),
            ] {
                if pad.is_pressed(button) {
                    keys |= key;
                }
            }
            keys |= stick(pad.value(Axis::LeftStickX), RIGHT, LEFT);
            keys |= stick(pad.value(Axis::LeftStickY), UP, DOWN);
        }
        (keys, connected)
    }
}

fn stick(value: f32, positive: u8, negative: u8) -> u8 {
    if value > STICK_THRESHOLD {
        positive
    } else if value < -STICK_THRESHOLD {
        negative
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stick_needs_a_deliberate_deflection() {
        assert_eq!(stick(0.3, RIGHT, LEFT), 0);
        assert_eq!(stick(0.9, RIGHT, LEFT), RIGHT);
        assert_eq!(stick(-0.9, UP, DOWN), DOWN);
    }
}
