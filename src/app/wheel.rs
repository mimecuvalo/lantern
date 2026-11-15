//! Wheel and trackpad deltas into whole rows.
//!
//! A trackpad sends many small pixel deltas. Rounding each to rows on its
//! own drops every one under half a row, so a slow scroll stalls and then
//! lurches; the fraction is carried over to the next event instead.

use winit::event::MouseScrollDelta;

/// Rows per notch of a line-based wheel, as Winamp scrolls.
const ROWS_PER_LINE: f64 = 3.0;

#[derive(Debug, Default)]
pub(super) struct Wheel {
    x: f64,
    y: f64,
}

impl Wheel {
    /// Whole steps to scroll by, `(across, down)`, positive right and down:
    /// rows of `row_height` logical pixels down, and `across_step` pixels
    /// across. `scale` turns a trackpad's physical pixels into logical ones.
    pub(super) fn steps(
        &mut self,
        delta: MouseScrollDelta,
        row_height: f64,
        across_step: f64,
        scale: f64,
    ) -> (i64, i64) {
        let (dx, dy) = match delta {
            MouseScrollDelta::LineDelta(x, y) => (
                -f64::from(x) * ROWS_PER_LINE * row_height / across_step,
                -f64::from(y) * ROWS_PER_LINE,
            ),
            MouseScrollDelta::PixelDelta(p) => {
                (-p.x / scale / across_step, -p.y / scale / row_height)
            }
        };
        (take(&mut self.x, dx), take(&mut self.y, dy))
    }
}

/// Add `d` to `carried` and take out its whole part. Turning back drops what
/// was carried the other way, so a reversal responds at once.
fn take(carried: &mut f64, d: f64) -> i64 {
    if d * *carried < 0.0 {
        *carried = 0.0;
    }
    *carried += d;
    let whole = carried.trunc();
    *carried -= whole;
    whole as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::dpi::PhysicalPosition;

    fn pixels(y: f64) -> MouseScrollDelta {
        MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, y))
    }

    #[test]
    fn small_trackpad_deltas_add_up() {
        let mut w = Wheel::default();
        // A row is 13 px; 4 px a time used to round to nothing, forever.
        let rows: i64 = (0..13)
            .map(|_| w.steps(pixels(-4.0), 13.0, 1.0, 1.0).1)
            .sum();
        assert_eq!(rows, 4);
    }

    #[test]
    fn reversing_drops_the_carried_fraction() {
        let mut w = Wheel::default();
        assert_eq!(w.steps(pixels(-10.0), 13.0, 1.0, 1.0).1, 0);
        assert_eq!(w.steps(pixels(10.0), 13.0, 1.0, 1.0).1, 0);
        assert_eq!(w.steps(pixels(5.0), 13.0, 1.0, 1.0).1, -1);
    }

    #[test]
    fn a_notch_is_three_rows() {
        let mut w = Wheel::default();
        let notch = MouseScrollDelta::LineDelta(0.0, -1.0);
        assert_eq!(w.steps(notch, 13.0, 1.0, 2.0), (0, 3));
    }
}
