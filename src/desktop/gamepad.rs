//! Gamepad input polled on the supervisor thread. Buttons use positional
//! Nintendo layout: the east face button is A and the south face button is B.

use gilrs::{Axis, Button, Gilrs};
use pokebrute::Result;

const A: u8 = 1;
const B: u8 = 2;
const SELECT: u8 = 4;
const START: u8 = 8;
const RIGHT: u8 = 16;
const LEFT: u8 = 32;
const UP: u8 = 64;
const DOWN: u8 = 128;
const STICK_THRESHOLD: f32 = 0.5;

pub struct Pads {
    gilrs: Option<Gilrs>,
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
