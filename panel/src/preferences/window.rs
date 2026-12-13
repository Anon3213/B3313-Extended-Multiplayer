//! The window's own preferences: where it was, and how wide its sidebar is.

/// Where the window was and how large, in logical pixels, to open there again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowPlacement {
    pub maximized: bool,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl WindowPlacement {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let mut words = text.split_whitespace();
        let maximized = match words.next()? {
            "maximized" => true,
            "windowed" => false,
            _ => return None,
        };
        let mut number = || words.next()?.parse::<f32>().ok().filter(|n| n.is_finite());
        let (x, y, width, height) = (number()?, number()?, number()?, number()?);
        (width > 0.0 && height > 0.0).then_some(Self {
            maximized,
            x,
            y,
            width,
            height,
        })
    }

    pub(super) fn format(&self) -> String {
        let state = if self.maximized {
            "maximized"
        } else {
            "windowed"
        };
        format!(
            "{state} {:.0} {:.0} {:.0} {:.0}",
            self.x, self.y, self.width, self.height
        )
    }
}

/// The expanded sidebar's width in pixels at 100% interface size, unless changed.
pub const SIDEBAR_WIDTH_DEFAULT: u16 = 232;
/// The narrowest it goes, still fitting every page's name and count.
pub const SIDEBAR_WIDTH_MIN: u16 = 180;
/// The widest, leaving the page most of the window.
pub const SIDEBAR_WIDTH_MAX: u16 = 360;

/// The collapsed sidebar's width at 100%: an icon's row and the sidebar's padding.
pub const SIDEBAR_COLLAPSED_WIDTH: u16 = 72;
/// Where dragging the sidebar's edge snaps between icons only and in full: two-thirds of the
/// way from the narrowest full width to the collapsed one, so a drag only a little past the
/// minimum does not collapse it by accident.
pub const SIDEBAR_SNAP_WIDTH: u16 =
    SIDEBAR_WIDTH_MIN - (SIDEBAR_WIDTH_MIN - SIDEBAR_COLLAPSED_WIDTH) * 2 / 3;

/// What a drag of the sidebar's edge to `pixels` from the window's left, at 100%, makes of it:
/// collapsed (None) past the snap point, otherwise in full at that width, within its range.
#[must_use]
pub fn dragged_sidebar(pixels: f32) -> Option<u16> {
    (pixels >= f32::from(SIDEBAR_SNAP_WIDTH)).then(|| sidebar_width(pixels))
}

/// A sidebar width, in pixels at 100%, kept within the range it may have.
#[must_use]
pub fn sidebar_width(pixels: f32) -> u16 {
    // `max` and `min` also turn NaN into the minimum.
    let width = pixels
        .round()
        .max(f32::from(SIDEBAR_WIDTH_MIN))
        .min(f32::from(SIDEBAR_WIDTH_MAX));
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "within SIDEBAR_WIDTH_MIN..=SIDEBAR_WIDTH_MAX, so it fits a u16 exactly"
    )]
    let width = width as u16;
    width
}
