//! The mini player's tooltip: the current title, which the shaded main
//! window has no room for, shown when the pointer rests on it.
//!
//! Not AppKit's tooltip, which waits long, shows only while Lantern is the
//! active app, and wears the system's colours. This is a small borderless
//! window that never takes focus, drawn in the skin's playlist colours and
//! font. The pointer is polled rather than tracked: an inactive app gets no
//! mouse-moved events, and hovering must work then too.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lantern_skin::Polygon;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowLevel};

use super::{App, PaneKind};
use crate::ui::blit::{self, Surface};
use crate::ui::font::TextStyle;
use crate::ui::gen_controls::rgb;
use crate::ui::{hit_test, layout};

/// How long the pointer rests before the tooltip shows.
const DELAY: Duration = Duration::from_millis(500);
/// How often the pointer is checked while the mini player is up: often
/// while it rests there, less so while it is elsewhere.
const POLL: Duration = Duration::from_millis(100);
const IDLE_POLL: Duration = Duration::from_millis(250);
/// Text size, padding, the box's height and the widest its text grows, in
/// logical pixels.
const FONT_PX: f32 = 11.0;
const PAD_X: i32 = 6;
const PAD_Y: i32 = 3;
const BOX_H: i32 = 20;
const MAX_TEXT_W: f32 = 360.0;
/// The chevron's height; it is twice as wide, its sides at 45 degrees.
const CHEVRON: i32 = 5;
/// Gap between the mini player and the chevron's tip.
const GAP: f64 = 1.0;

enum Pointer {
    Away,
    /// Over a button, the seek bar or another control.
    OnControl,
    /// Over the strip itself, where the title would be.
    OnStrip,
}

#[derive(Default)]
pub(super) struct Tooltip {
    window: Option<Arc<Window>>,
    surface: Option<softbuffer::Surface<Arc<Window>, Arc<Window>>>,
    /// Since when the pointer has rested on the mini player.
    hover_since: Option<Instant>,
    /// The text showing, if the tooltip is up.
    showing: Option<String>,
    /// A click hides it until the pointer leaves and comes back.
    suppressed: bool,
}

impl App {
    /// Whether the mini player is up, and so whether to watch the pointer.
    fn tooltip_watching(&self) -> bool {
        self.pane(PaneKind::Main)
            .is_some_and(|p| p.shaded && p.visible)
    }

    /// When next to check the pointer, if the mini player is up.
    pub(super) fn tooltip_due(&self, now: Instant) -> Option<Instant> {
        let every = if self.tooltip.hover_since.is_some() {
            POLL
        } else {
            IDLE_POLL
        };
        self.tooltip_watching().then(|| now + every)
    }

    /// Show, move on or hide the tooltip for where the pointer is now.
    pub(super) fn service_tooltip(&mut self, event_loop: &ActiveEventLoop, now: Instant) {
        // A window being dragged leaves the pointer behind it for a frame
        // at a time; reading that as leaving and coming back would bring the
        // tooltip up mid-drag. It stays down until the pointer leaves after.
        if self.drag.is_some() {
            self.tooltip.suppressed = true;
            self.hide_tooltip();
            return;
        }
        let at = if self.tooltip_watching() {
            self.pointer_on_main()
        } else {
            Pointer::Away
        };
        match at {
            Pointer::Away => {
                self.tooltip.suppressed = false;
                self.tooltip.hover_since = None;
                self.hide_tooltip();
                return;
            }
            // Buttons and the seek bar are for using, not reading: the
            // tooltip keeps out of their way, and the rest starts over.
            Pointer::OnControl => {
                self.tooltip.hover_since = None;
                self.hide_tooltip();
                return;
            }
            Pointer::OnStrip => {}
        }
        let since = *self.tooltip.hover_since.get_or_insert(now);
        if self.tooltip.suppressed || now < since + DELAY {
            return;
        }
        let text = self.current_title(self.info.as_ref());
        if text != self.tooltip.showing {
            match text {
                Some(text) => self.show_tooltip(event_loop, text),
                None => self.hide_tooltip(),
            }
        }
    }

    /// A press anywhere puts the tooltip away, as a system one goes.
    pub(super) fn dismiss_tooltip(&mut self) {
        self.tooltip.suppressed = true;
        self.hide_tooltip();
    }

    /// Where the pointer is, read from the screen: an inactive app gets no
    /// mouse-moved events, so the pane's own cursor would be stale.
    fn pointer_on_main(&self) -> Pointer {
        #[cfg(target_os = "macos")]
        let at = crate::platform::macos::cursor_position();
        #[cfg(not(target_os = "macos"))]
        let at: Option<(f64, f64)> = None;
        let (Some((x, y)), Some(r), Some(pane)) =
            (at, self.rect(PaneKind::Main), self.pane(PaneKind::Main))
        else {
            return Pointer::Away;
        };
        if !(x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h) {
            return Pointer::Away;
        }
        // Screen points to skin pixels: double size makes each two.
        let factor = r.w / f64::from(self.logical_size(PaneKind::Main).0);
        let local = |v: f64| (v / factor.max(1.0)).floor() as i32;
        match hit_test(&pane.widgets, local(x - r.x), local(y - r.y)) {
            None | Some(layout::TITLE_DRAG) => Pointer::OnStrip,
            Some(_) => Pointer::OnControl,
        }
    }

    fn hide_tooltip(&mut self) {
        if self.tooltip.showing.take().is_some()
            && let Some(w) = &self.tooltip.window
        {
            #[cfg(target_os = "macos")]
            crate::platform::macos::order_out(w);
            #[cfg(not(target_os = "macos"))]
            w.set_visible(false);
        }
    }

    fn show_tooltip(&mut self, event_loop: &ActiveEventLoop, text: String) {
        if self.tooltip.window.is_none() && !self.create_tooltip(event_loop) {
            return;
        }
        let Some(font) = self.font.as_ref() else {
            return;
        };
        let Some(main) = self.rect(PaneKind::Main) else {
            return;
        };
        let (Some(window), Some(surface)) = (&self.tooltip.window, &mut self.tooltip.surface)
        else {
            return;
        };
        let scale = window.scale_factor();
        let style = |s: f64| TextStyle {
            px: FONT_PX * s as f32,
            spacing: 0.0,
        };
        let fitted = font.fit(&text, style(1.0), MAX_TEXT_W);
        let text_w = font.width(&fitted, style(1.0)).ceil() as i32;
        let (w, h) = (text_w + 2 * PAD_X, BOX_H);

        // Below the mini player, the chevron under the pointer; above it,
        // pointing down, if the screen ends first.
        #[cfg(target_os = "macos")]
        let (pointer_x, screens) = (
            crate::platform::macos::cursor_position().map_or(main.x, |p| p.0),
            crate::platform::macos::visible_screen_rects(),
        );
        #[cfg(not(target_os = "macos"))]
        let (pointer_x, screens): (f64, Vec<(f64, f64, f64, f64)>) = (main.x, Vec::new());
        let screen = screens
            .iter()
            .find(|s| pointer_x >= s.0 && pointer_x < s.0 + s.2)
            .copied();
        let full_h = f64::from(h + CHEVRON);
        let mut x = (pointer_x - f64::from(w) / 2.0).round();
        let mut y = main.y + main.h + GAP;
        let mut below = true;
        if let Some((sx, sy, sw, sh)) = screen {
            x = x.clamp(sx, (sx + sw - f64::from(w)).max(sx));
            if y + full_h > sy + sh {
                y = main.y - GAP - full_h;
                below = false;
            }
        }
        let shape = Shape::new(w, h, (pointer_x - x).round() as i32, below);
        let _ = window.request_inner_size(LogicalSize::new(w, h + CHEVRON));
        window.set_outer_position(LogicalPosition::new(x, y));
        #[cfg(target_os = "macos")]
        crate::platform::macos::set_window_region(window, &shape.outline(), 1.0);

        // Paint at physical resolution, so the text is sharp on Retina.
        let s = scale.round().max(1.0) as i32;
        let (pw, ph) = ((w * s) as u32, ((h + CHEVRON) * s) as u32);
        let (Some(nw), Some(nh)) = (NonZeroU32::new(pw), NonZeroU32::new(ph)) else {
            return;
        };
        if surface.resize(nw, nh).is_err() {
            return;
        }
        let Ok(mut buffer) = surface.buffer_mut() else {
            return;
        };
        let colours = self
            .skin
            .as_ref()
            .map(|s| s.playlist_style.clone())
            .unwrap_or_default();
        let (bg, edge) = (rgb(colours.normal_bg), rgb(colours.normal));
        let mut dst = Surface::new(&mut buffer, pw, ph);
        shape.paint(&mut dst, s, bg, edge);
        let baseline = (shape.box_y + PAD_Y) * s + (FONT_PX * s as f32).round() as i32;
        font.draw(
            &mut dst,
            &fitted,
            ((PAD_X * s) as f32, baseline),
            style(f64::from(s)),
            rgb(colours.current),
        );
        let _ = buffer.present();
        #[cfg(target_os = "macos")]
        {
            crate::platform::macos::tag_frame_srgb(window);
            crate::platform::macos::order_front_quietly(window);
        }
        #[cfg(not(target_os = "macos"))]
        window.set_visible(true);
        self.tooltip.showing = Some(text);
    }

    fn create_tooltip(&mut self, event_loop: &ActiveEventLoop) -> bool {
        // Transparent, so the region mask's cut-outs beside the chevron
        // show the desktop.
        let mut attrs = Window::default_attributes()
            .with_title("Lantern")
            .with_transparent(true)
            .with_inner_size(LogicalSize::new(10.0, 10.0))
            .with_resizable(false)
            .with_decorations(false)
            .with_visible(false)
            .with_active(false)
            .with_window_level(WindowLevel::AlwaysOnTop);
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::WindowAttributesExtMacOS;
            attrs = attrs.with_has_shadow(true);
        }
        let Ok(window) = event_loop.create_window(attrs).map(Arc::new) else {
            return false;
        };
        #[cfg(target_os = "macos")]
        {
            crate::platform::macos::use_srgb(&window);
            crate::platform::macos::make_passive(&window);
        }
        let Some(context) = self.context.as_ref() else {
            return false;
        };
        let Ok(surface) = softbuffer::Surface::new(context, Arc::clone(&window)) else {
            return false;
        };
        self.tooltip.window = Some(window);
        self.tooltip.surface = Some(surface);
        true
    }
}

/// The tooltip's outline in logical pixels: a box, and a chevron on the
/// side facing the mini player, its tip at `tip`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    w: i32,
    h: i32,
    tip: i32,
    /// The box's top; the chevron is above it when the tooltip is below.
    box_y: i32,
    below: bool,
}

impl Shape {
    fn new(w: i32, h: i32, tip: i32, below: bool) -> Self {
        // Keep the chevron off the box's corners.
        let margin = CHEVRON + 2;
        let tip = tip.clamp(margin, (w - margin).max(margin));
        let box_y = if below { CHEVRON } else { 0 };
        Self {
            w,
            h,
            tip,
            box_y,
            below,
        }
    }

    /// The window's region: the box, and the chevron reaching a pixel into
    /// it so the two meet without a seam.
    fn outline(&self) -> Vec<Polygon> {
        let (w, t, y0, y1) = (self.w, self.tip, self.box_y, self.box_y + self.h);
        let c = CHEVRON;
        let chevron = if self.below {
            vec![(t - c - 1, c + 1), (t, 0), (t + c + 1, c + 1)]
        } else {
            vec![(t - c - 1, y1 - 1), (t, y1 + c), (t + c + 1, y1 - 1)]
        };
        vec![
            Polygon {
                points: vec![(0, y0), (w, y0), (w, y1), (0, y1)],
            },
            Polygon { points: chevron },
        ]
    }

    /// Fill and frame it at `s` physical pixels per logical one: a frame
    /// `s` thick, open where the chevron joins the box.
    fn paint(&self, dst: &mut Surface<'_>, s: i32, bg: u32, edge: u32) {
        let (w, y0, h) = (self.w * s, self.box_y * s, self.h * s);
        let (pw, ph) = (dst.width, dst.height);
        let px = |dst: &mut Surface<'_>, x: i32, y: i32, c: u32| {
            blit::fill_rect(dst, x, y, 1, 1, c, 1);
        };
        blit::fill_rect(dst, 0, 0, pw, ph, bg, 1);
        let (wu, su) = (w as u32, s as u32);
        blit::fill_rect(dst, 0, y0, wu, su, edge, 1);
        blit::fill_rect(dst, 0, y0 + h - s, wu, su, edge, 1);
        blit::fill_rect(dst, 0, y0, su, h as u32, edge, 1);
        blit::fill_rect(dst, w - s, y0, su, h as u32, edge, 1);
        // Row r of the chevron counts from its tip; it spans 2r + 2 pixels
        // about the tip, its outer `s` each side the edge colour. Its rows
        // carry on through the box's frame, opening it, the sides meeting
        // the frame without a gap.
        let tip = self.tip * s;
        let rows = CHEVRON * s;
        for r in 0..rows + s {
            let y = if self.below { r } else { y0 + h - 1 + rows - r };
            let (left, right) = (tip - r - 1, tip + r + 1);
            for x in left..right {
                let on_edge = x < left + s || x >= right - s;
                px(dst, x, y, if on_edge { edge } else { bg });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chevron_keeps_off_the_corners() {
        assert_eq!(Shape::new(100, 20, 0, true).tip, CHEVRON + 2);
        assert_eq!(Shape::new(100, 20, 500, true).tip, 100 - CHEVRON - 2);
        assert_eq!(Shape::new(100, 20, 40, true).tip, 40);
    }

    #[test]
    fn chevron_faces_the_mini_player() {
        let below = Shape::new(100, 20, 40, true).outline();
        assert_eq!(below[1].points[1], (40, 0), "tip up, at the top");
        assert_eq!(below[0].points[0], (0, CHEVRON), "box under it");
        let above = Shape::new(100, 20, 40, false).outline();
        assert_eq!(above[1].points[1], (40, 20 + CHEVRON), "tip down");
        assert_eq!(above[0].points[0], (0, 0));
    }

    #[test]
    fn chevron_opens_into_the_box() {
        let shape = Shape::new(40, 20, 20, true);
        let mut pixels = vec![0u32; 40 * 25];
        let mut dst = Surface::new(&mut pixels, 40, 25);
        shape.paint(&mut dst, 1, 1, 2);
        let at = |x: usize, y: usize| pixels[y * 40 + x];
        // The box's top edge, away from the chevron; open under it.
        assert_eq!(at(2, CHEVRON as usize), 2);
        assert_eq!(at(20, CHEVRON as usize), 1);
        // The chevron's sides are edge, its inside fill.
        assert_eq!(at(19, 0), 2);
        assert_eq!(at(20, 3), 1);
    }
}
