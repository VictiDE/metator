//! Master and stack: a master area with one or more windows beside a stack
//! of the rest, as in dwm and xmonad's Tall.
//!
//! The master area takes `ratio` of the area on its side (left by default;
//! [`Message::Rotate`] turns it to top, right, bottom); its windows share
//! it equally, one below the other (side by side when the master area is at
//! the top or bottom), and so do the stack's. With no master or no stack
//! window, the others take the whole area. `grow-column` and
//! `shrink-column` change the ratio, a pointer resize on the edge between
//! the two sets it, [`Message::MasterCount`] changes how many masters.

use crate::geom::Rect;

use super::ordered::{Shape, ratio, split_even};
use super::{LayoutInfo, LayoutParams, Message, Orientation};

#[derive(Debug, Clone, PartialEq)]
pub struct MasterStack {
    pub ratio: f64,
    pub masters: usize,
    pub orientation: Orientation,
    /// The parameters last applied: a change of the settings resets the
    /// numbers, the same settings again leave this workspace's own alone.
    seen: Option<(f64, usize, Orientation)>,
}

impl Default for MasterStack {
    fn default() -> Self {
        let p = LayoutParams::default();
        MasterStack {
            ratio: p.master_ratio,
            masters: p.masters,
            orientation: p.orientation,
            seen: None,
        }
    }
}

impl MasterStack {
    /// The master area lies across from the stack (left or right).
    fn across(&self) -> bool {
        matches!(self.orientation, Orientation::Left | Orientation::Right)
    }

    /// Whether both parts are there for `n` windows.
    fn split(&self, n: usize) -> bool {
        self.masters > 0 && self.masters < n
    }
}

impl Shape for MasterStack {
    fn name(&self) -> &'static str {
        "master-stack"
    }

    fn rects(&self, n: usize, _active: usize, area: Rect) -> Vec<Rect> {
        let across = self.across();
        if !self.split(n) {
            // One part only: the windows share the whole area the way
            // they share their part.
            return split_even(area, n, !across);
        }
        let m = self.masters;
        let r = self.ratio;
        let (master, stack) = match self.orientation {
            Orientation::Left => (
                Rect::new(area.x, area.y, area.w * r, area.h),
                Rect::new(area.x + area.w * r, area.y, area.w * (1.0 - r), area.h),
            ),
            Orientation::Right => (
                Rect::new(area.x + area.w * (1.0 - r), area.y, area.w * r, area.h),
                Rect::new(area.x, area.y, area.w * (1.0 - r), area.h),
            ),
            Orientation::Top => (
                Rect::new(area.x, area.y, area.w, area.h * r),
                Rect::new(area.x, area.y + area.h * r, area.w, area.h * (1.0 - r)),
            ),
            Orientation::Bottom => (
                Rect::new(area.x, area.y + area.h * (1.0 - r), area.w, area.h * r),
                Rect::new(area.x, area.y, area.w, area.h * (1.0 - r)),
            ),
        };
        let mut out = split_even(master, m, !across);
        out.extend(split_even(stack, n - m, !across));
        out
    }

    fn set_params(&mut self, params: &LayoutParams) {
        let now = (params.master_ratio, params.masters, params.orientation);
        if self.seen != Some(now) {
            self.ratio = ratio(params.master_ratio);
            self.masters = params.masters;
            self.orientation = params.orientation;
            self.seen = Some(now);
        }
    }

    fn message(&mut self, message: Message, _n: usize, _active: usize) -> bool {
        match message {
            Message::ResizeColumn(delta) => {
                let new = ratio(self.ratio + delta);
                let changed = (new - self.ratio).abs() > 1e-9;
                self.ratio = new;
                changed
            }
            Message::MasterCount(by) => {
                let new = (self.masters as i64 + i64::from(by)).clamp(0, 64) as usize;
                let changed = new != self.masters;
                self.masters = new;
                changed
            }
            Message::Rotate => {
                self.orientation = self.orientation.turned();
                true
            }
            _ => false,
        }
    }

    fn share(&self, index: usize, n: usize, across: bool) -> Option<f64> {
        if !self.split(n) || across != self.across() {
            return None;
        }
        Some(if index < self.masters {
            self.ratio
        } else {
            1.0 - self.ratio
        })
    }

    fn set_share(&mut self, index: usize, n: usize, across: bool, value: f64) -> bool {
        if !self.split(n) || across != self.across() {
            return false;
        }
        let new = ratio(if index < self.masters { value } else { 1.0 - value });
        let changed = (new - self.ratio).abs() > 1e-9;
        self.ratio = new;
        changed
    }

    fn info(&self, info: &mut LayoutInfo) {
        info.ratio = Some(self.ratio);
        info.masters = Some(self.masters);
        info.orientation = Some(self.orientation);
    }

    fn saved(&self) -> Option<String> {
        Some(format!("{},{},{}", self.ratio, self.masters, self.orientation.name()))
    }

    fn restore(&mut self, saved: &str) {
        let mut parts = saved.split(',');
        let (Some(r), Some(m), Some(o)) = (parts.next(), parts.next(), parts.next()) else {
            return;
        };
        if let (Ok(r), Ok(m), Some(o)) = (r.parse::<f64>(), m.parse::<usize>(), Orientation::from_name(o))
            && r.is_finite()
        {
            self.ratio = ratio(r);
            self.masters = m.min(64);
            self.orientation = o;
        }
    }
}
