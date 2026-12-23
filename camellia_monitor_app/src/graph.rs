// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The Resources page's two drawings, as quads: a history graph (one bar per
//! sample, newest on the right) and a stacked meter (a breakdown's parts
//! side by side). iced's canvas is not built in the tree's libcosmic (no
//! `canvas` feature), and these need nothing it adds: a few dozen filled
//! rectangles each, which every renderer draws (tiny-skia and wgpu).

use camellia_monitor::ring::Ring;
use cosmic::iced::advanced::layout::{self, Layout};
use cosmic::iced::advanced::renderer::{self, Quad};
use cosmic::iced::advanced::widget::{self, Widget};
use cosmic::iced::{Border, Color, Element, Length, Rectangle, Size, mouse};

/// Corner radius of a graph's and a meter's background.
const RADIUS: f32 = 4.0;

/// The corners of a part at `(x, y, w, h)` inside a track `width` x
/// `height` with `radius` corners: a corner the part shares with the track
/// is rounded as the track's, so nothing pokes out past it (most visible in
/// the applet's 10 px sparklines). Each is at most half the part's size.
pub fn corners(x: f32, y: f32, w: f32, h: f32, width: f32, height: f32, radius: f32) -> [f32; 4] {
    const EDGE: f32 = 0.5;
    let r = radius.min(w / 2.0).min(h / 2.0).max(0.0);
    let (left, right) = (x <= EDGE, x + w >= width - EDGE);
    let (top, bottom) = (y <= EDGE, y + h >= height - EDGE);
    let at = |a: bool, b: bool| if a && b { r } else { 0.0 };
    // top_left, top_right, bottom_right, bottom_left
    [at(top, left), at(top, right), at(bottom, right), at(bottom, left)]
}

fn radius_of(
    [top_left, top_right, bottom_right, bottom_left]: [f32; 4],
) -> cosmic::iced::border::Radius {
    cosmic::iced::border::Radius { top_left, top_right, bottom_right, bottom_left }
}

/// A colour named by its role, resolved from the theme when drawn, so the
/// graphs follow a theme change like everything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hue {
    Accent,
    Purple,
    Orange,
    Yellow,
    Green,
    Muted,
    Warning,
    Destructive,
}

impl Hue {
    pub fn color(self, theme: &cosmic::Theme) -> Color {
        let cosmic = theme.cosmic();
        let palette = &cosmic.palette;
        match self {
            Hue::Accent => cosmic.accent_color().into(),
            Hue::Purple => palette.ext_purple.into(),
            Hue::Orange => palette.ext_orange.into(),
            Hue::Yellow => palette.ext_yellow.into(),
            Hue::Green => cosmic.success_color().into(),
            Hue::Muted => {
                let mut c: Color = cosmic.on_bg_color().into();
                c.a = 0.4;
                c
            }
            Hue::Warning => cosmic.warning_color().into(),
            Hue::Destructive => cosmic.destructive_color().into(),
        }
    }
}

/// Where bar `i` of `capacity` starts and how wide it is, across `width`:
/// edges on whole multiples of `width / capacity`, so bars tile with no
/// gaps or overlaps. Bar `capacity - 1` is the newest.
pub fn bar_span(i: usize, capacity: usize, width: f32) -> (f32, f32) {
    let step = width / capacity.max(1) as f32;
    let x0 = (i as f32 * step).round();
    let x1 = ((i + 1) as f32 * step).round();
    (x0, (x1 - x0).max(0.0))
}

/// A history: `values` scaled so `max` fills the height, oldest on the left,
/// an empty ring's slots blank.
pub struct Graph<'a> {
    values: &'a Ring,
    max: f32,
    hue: Hue,
    height: f32,
}

pub fn graph(values: &Ring, max: f32, hue: Hue) -> Graph<'_> {
    Graph { values, max, hue, height: 64.0 }
}

impl Graph<'_> {
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }
}

/// The track under a graph's bars and a meter's parts: the text colour,
/// faint, so it shows on whatever card it sits on.
fn background(theme: &cosmic::Theme) -> Color {
    let mut c: Color = theme.cosmic().on_bg_component_color().into();
    c.a = 0.08;
    c
}

impl<Message> Widget<Message, cosmic::Theme, cosmic::Renderer> for Graph<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(self.height))
    }

    fn layout(
        &mut self,
        _tree: &mut widget::Tree,
        _renderer: &cosmic::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.resolve(Length::Fill, Length::Fixed(self.height), Size::ZERO))
    }

    fn draw(
        &self,
        _tree: &widget::Tree,
        renderer: &mut cosmic::Renderer,
        theme: &cosmic::Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        use cosmic::iced::advanced::Renderer as _;
        let b = layout.bounds();
        if !(b.width > 0.0 && b.height > 0.0) {
            return;
        }
        renderer.fill_quad(
            Quad {
                bounds: b,
                border: Border { radius: RADIUS.into(), ..Border::default() },
                ..Quad::default()
            },
            background(theme),
        );
        let capacity = self.values.capacity();
        let max = if self.max > 0.0 { self.max } else { 1.0 };
        // The newest sample is the last slot; an unfilled ring leaves the
        // left blank rather than stretching what it has.
        let first = capacity - self.values.len();
        let color = self.hue.color(theme);
        for (n, v) in self.values.iter().enumerate() {
            let fraction = (v / max).clamp(0.0, 1.0);
            // Nothing, or not a number (a NaN reading draws nothing).
            if !(fraction > 0.0) {
                continue;
            }
            let (x, w) = bar_span(first + n, capacity, b.width);
            let h = (fraction * b.height).max(1.0);
            let y = b.height - h;
            renderer.fill_quad(
                Quad {
                    bounds: Rectangle { x: b.x + x, y: b.y + y, width: w, height: h },
                    border: Border {
                        radius: radius_of(corners(x, y, w, h, b.width, b.height, RADIUS)),
                        ..Border::default()
                    },
                    ..Quad::default()
                },
                color,
            );
        }
    }
}

impl<'a, Message: 'a> From<Graph<'a>> for Element<'a, Message, cosmic::Theme, cosmic::Renderer> {
    fn from(g: Graph<'a>) -> Self {
        Element::new(g)
    }
}

/// A breakdown: each part's share of `total` as a run of its colour, left to
/// right, the rest the background.
pub struct Meter {
    parts: Vec<(u64, Hue)>,
    total: u64,
    height: f32,
}

pub fn meter(parts: Vec<(u64, Hue)>, total: u64) -> Meter {
    Meter { parts, total, height: 12.0 }
}

/// Each part's start and width across `width`, in order, clipped at the
/// end: rounding never pushes the last part past the meter.
pub fn meter_spans(parts: &[u64], total: u64, width: f32) -> Vec<(f32, f32)> {
    let mut out = Vec::with_capacity(parts.len());
    if total == 0 {
        return out;
    }
    let mut acc = 0u64;
    for &p in parts {
        let x0 = (acc as f64 / total as f64 * width as f64).round() as f32;
        acc = acc.saturating_add(p).min(total);
        let x1 = (acc as f64 / total as f64 * width as f64).round() as f32;
        out.push((x0, (x1 - x0).max(0.0)));
    }
    out
}

impl<Message> Widget<Message, cosmic::Theme, cosmic::Renderer> for Meter {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(self.height))
    }

    fn layout(
        &mut self,
        _tree: &mut widget::Tree,
        _renderer: &cosmic::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.resolve(Length::Fill, Length::Fixed(self.height), Size::ZERO))
    }

    fn draw(
        &self,
        _tree: &widget::Tree,
        renderer: &mut cosmic::Renderer,
        theme: &cosmic::Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        use cosmic::iced::advanced::Renderer as _;
        let b = layout.bounds();
        if !(b.width > 0.0 && b.height > 0.0) {
            return;
        }
        renderer.fill_quad(
            Quad {
                bounds: b,
                border: Border { radius: RADIUS.into(), ..Border::default() },
                ..Quad::default()
            },
            background(theme),
        );
        let sizes: Vec<u64> = self.parts.iter().map(|(s, _)| *s).collect();
        for ((x, w), (_, hue)) in
            meter_spans(&sizes, self.total, b.width).into_iter().zip(&self.parts)
        {
            if w <= 0.0 {
                continue;
            }
            renderer.fill_quad(
                Quad {
                    bounds: Rectangle { x: b.x + x, y: b.y, width: w, height: b.height },
                    border: Border {
                        radius: radius_of(corners(x, 0.0, w, b.height, b.width, b.height, RADIUS)),
                        ..Border::default()
                    },
                    ..Quad::default()
                },
                hue.color(theme),
            );
        }
    }
}

impl<'a, Message: 'a> From<Meter> for Element<'a, Message, cosmic::Theme, cosmic::Renderer> {
    fn from(m: Meter) -> Self {
        Element::new(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_tile_the_width_exactly() {
        let width = 301.0;
        let mut end = 0.0;
        for i in 0..60 {
            let (x, w) = bar_span(i, 60, width);
            assert_eq!(x, end, "bar {i} starts where the last ended");
            end = x + w;
        }
        assert_eq!(end, width);
        assert_eq!(bar_span(0, 0, 10.0), (0.0, 10.0), "a zero capacity draws one bar, no panic");
    }

    #[test]
    fn a_part_is_rounded_only_where_it_meets_the_tracks_corners() {
        // A short bar at the bottom left: its bottom left corner only.
        assert_eq!(corners(0.0, 8.0, 2.0, 2.0, 40.0, 10.0, 4.0), [0.0, 0.0, 0.0, 1.0]);
        // A full-height bar at the right edge: both right corners.
        assert_eq!(corners(38.0, 0.0, 2.0, 10.0, 40.0, 10.0, 4.0), [0.0, 1.0, 1.0, 0.0]);
        // In the middle: square.
        assert_eq!(corners(10.0, 0.0, 2.0, 10.0, 40.0, 10.0, 4.0), [0.0; 4]);
        // A meter filled end to end: the track's own corners.
        assert_eq!(corners(0.0, 0.0, 200.0, 12.0, 200.0, 12.0, 4.0), [4.0; 4]);
    }

    #[test]
    fn meter_parts_are_proportional_and_never_overrun() {
        assert_eq!(meter_spans(&[25, 25], 100, 200.0), [(0.0, 50.0), (50.0, 50.0)]);
        assert_eq!(meter_spans(&[80, 80], 100, 100.0), [(0.0, 80.0), (80.0, 20.0)], "clipped");
        assert!(meter_spans(&[1], 0, 100.0).is_empty(), "nothing to divide");
        let spans = meter_spans(&[1, 1, 1], 3, 100.0);
        assert_eq!(spans.iter().map(|s| s.1).sum::<f32>(), 100.0, "rounding loses nothing");
    }
}
