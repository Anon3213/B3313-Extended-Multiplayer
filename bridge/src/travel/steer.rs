//! Steering Mario on foot: the stick toward a point, turned by the camera, and A to jump.

use super::{
    A_BUTTON, CLIMB_HEIGHT, CLIMB_REACH, HOLD_FRAMES, JUMP_EVERY, JUMP_FOR, STICK_EDGE,
    STUCK_AFTER, STUCK_DISTANCE,
};
use crate::game::Mario;
use crate::mailbox::HeldPad;
use std::f32::consts::TAU;
use std::time::Instant;

/// The stick that sends Mario from `from` toward `to`, with the camera at `camera_yaw`.
///
/// The game turns the stick into the way Mario is to go as `atan2s(-y, x)` plus the camera's
/// angle, in its angle units, where 0 is toward +Z and a quarter turn toward +X (`mario.c`,
/// `update_mario_joystick_inputs`). So the stick for a way is that way less the camera's angle:
/// pushed up, Mario goes away from the camera.
#[must_use]
pub fn stick_toward(from: [f32; 3], to: [f32; 3], camera_yaw: i16) -> [i8; 2] {
    let (dx, dz) = (to[0] - from[0], to[2] - from[2]);
    if dx == 0.0 && dz == 0.0 {
        return [0, 0];
    }
    let turn = dx.atan2(dz) - f32::from(camera_yaw) * TAU / 65536.0;
    [stick_value(turn.sin()), stick_value(-turn.cos())]
}

/// A stick's push, from -1 to 1 of the way to its edge, as the controller reports it.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "clamped to the stick's range first, so the value fits an i8; there is no checked \
              conversion from a float"
)]
#[must_use]
pub fn stick_value(share: f32) -> i8 {
    (share.clamp(-1.0, 1.0) * STICK_EDGE).round() as i8
}

/// How far apart two points are, seen from above.
#[must_use]
pub fn flat_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[2] - b[2])
}

/// Steering on foot: the stick toward a point, and A now and then to jump.
#[derive(Debug, Default)]
pub(super) struct Steer {
    /// Where Mario was when last checked for being stuck, and when.
    checked: Option<(Instant, [f32; 3])>,
    stuck: bool,
    /// Until when A is held for a jump, and when the next may begin.
    jump_until: Option<Instant>,
    next_jump: Option<Instant>,
}

impl Steer {
    /// The controller that takes `mario` toward `to`; `eager` jumps whenever it may, as into
    /// a painting.
    pub(super) fn toward(
        &mut self,
        mario: &Mario,
        to: [f32; 3],
        now: Instant,
        eager: bool,
    ) -> HeldPad {
        self.note_progress(mario.position, now);
        let climb = to[1] - mario.position[1] > CLIMB_HEIGHT
            && flat_distance(mario.position, to) < CLIMB_REACH;
        let may_jump = self.next_jump.is_none_or(|next| now >= next);
        if may_jump && (eager || climb || self.stuck) {
            self.jump_until = Some(now + JUMP_FOR);
            self.next_jump = Some(now + JUMP_EVERY);
            self.stuck = false;
        }
        let jumping = self.jump_until.is_some_and(|until| now < until);
        HeldPad {
            buttons: if jumping { A_BUTTON } else { 0 },
            stick: stick_toward(mario.position, to, mario.camera_yaw.unwrap_or(0)),
            frames: HOLD_FRAMES,
        }
    }

    fn note_progress(&mut self, position: [f32; 3], now: Instant) {
        match self.checked {
            Some((at, from)) if now.saturating_duration_since(at) >= STUCK_AFTER => {
                self.stuck = flat_distance(from, position) < STUCK_DISTANCE;
                self.checked = Some((now, position));
            }
            Some(_) => {}
            None => self.checked = Some((now, position)),
        }
    }

    /// Mario stands: the next walk starts its checks afresh.
    pub(super) fn rest(&mut self) {
        *self = Self::default();
    }
}
