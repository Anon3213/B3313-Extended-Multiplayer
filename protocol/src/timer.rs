//! A session's timer and each player's stars since it was last reset (`Packet::Timer`), sent
//! whole by the server as a player joins, whenever either changes, and again now and then.
//! Each bridge shows them in its game's list of players: the time in its own player's row, and
//! each player's stars after their name.

use crate::SESSION_SIZE;
use std::time::Duration;

/// The bytes a timer takes on the wire: whether it runs, the milliseconds it has counted, and
/// each player number's stars.
pub(crate) const TIMER_SIZE: usize = 1 + 4 + 2 * SESSION_SIZE;

/// The session's timer as the server last had it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timer {
    /// Whether it is counting: if so, its time goes on from `counted` as the packet arrives.
    pub running: bool,
    /// What it had counted as the packet was sent, to the millisecond, up to 49 days.
    pub counted: Duration,
    /// The stars each player collected since the timer was last reset, by their number now: a
    /// number nobody has is 0.
    pub stars: [u16; SESSION_SIZE],
}

/// A time as the timer shows it, in whole seconds: `0:05` and `12:34` within the first hour,
/// `1:02:03` after it.
#[must_use]
pub fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours == 0 {
        format!("{minutes}:{seconds:02}")
    } else {
        format!("{hours}:{minutes:02}:{seconds:02}")
    }
}

/// Writes a timer, as `decode` reads it back.
pub(crate) fn encode(out: &mut Vec<u8>, timer: &Timer) {
    out.push(u8::from(timer.running));
    let millis = u32::try_from(timer.counted.as_millis()).unwrap_or(u32::MAX);
    out.extend_from_slice(&millis.to_be_bytes());
    for count in timer.stars {
        out.extend_from_slice(&count.to_be_bytes());
    }
}

/// The timer the wire's fields say, if they say one: whether it runs is 0 or 1.
pub(crate) fn decode(bytes: [u8; TIMER_SIZE]) -> Option<Timer> {
    let (&[running], rest) = bytes.split_first_chunk::<1>()?;
    let running = match running {
        0 => false,
        1 => true,
        _ => return None,
    };
    let (millis, rest) = rest.split_first_chunk::<4>()?;
    let mut stars = [0; SESSION_SIZE];
    let (counts, _) = rest.as_chunks::<2>();
    for (count, bytes) in stars.iter_mut().zip(counts) {
        *count = u16::from_be_bytes(*bytes);
    }
    Some(Timer {
        running,
        counted: Duration::from_millis(u64::from(u32::from_be_bytes(*millis))),
        stars,
    })
}

#[cfg(test)]
mod tests {
    use super::clock;
    use std::time::Duration;

    #[test]
    fn the_clock_shows_whole_seconds_and_hours_only_once_there_are_any() {
        let at = |seconds: u64, millis: u64| {
            clock(Duration::from_secs(seconds) + Duration::from_millis(millis))
        };
        assert_eq!(at(0, 0), "0:00");
        assert_eq!(at(5, 999), "0:05", "a second is shown once it is whole");
        assert_eq!(at(754, 0), "12:34");
        assert_eq!(at(3599, 0), "59:59");
        assert_eq!(at(3600, 0), "1:00:00");
        assert_eq!(at(3723, 0), "1:02:03");
        assert_eq!(at(100 * 3600, 0), "100:00:00");
    }
}
