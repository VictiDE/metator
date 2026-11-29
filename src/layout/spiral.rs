//! Spiral and dwindle: binary space partitions. Each window but the last
//! takes `ratio` of what is left and leaves the rest to the next, the
//! splits turning between across and down.
//!
//! - **Spiral**: the parts go round inwards: left, top, right, bottom, ...
//! - **Dwindle**: always left or top, so the windows get smaller towards
//!   the bottom right corner.
//!
//! [`Message::Rotate`] starts with a split down instead of across;
//! `grow-column` and `shrink-column` change the ratio, a pointer resize on
//! a split sets it.

use crate::geom::Rect;

use super::ordered::{Shape, ratio};
use super::{LayoutInfo, LayoutParams, Message};

#[derive(Debug, Clone, PartialEq)]
pub struct Spiral {
    /// Spiral (true) or dwindle.
    pub spiral: bool,
    pub ratio: f64,
    /// The first split is across (the first window on the left).
    pub across_first: bool,
    seen: Option<f64>,
}

impl Spiral {
    pub fn turning() -> Spiral {
        Spiral {
            spiral: true,
            ratio: LayoutParams::default().split_ratio,
            across_first: true,
            seen: None,
        }
    }

    pub fn dwindle() -> Spiral {
        Spiral {
            spiral: false,
            ..Spiral::turning()
        }
    }

    /// Whether split `i` is across (a vertical line).
    fn across(&self, i: usize) -> bool {
        (i % 2 == 0) == self.across_first
    }
}

impl Shape for Spiral {
    fn name(&self) -> &'static str {
        if self.spiral { "spiral" } else { "dwindle" }
    }

    fn rects(&self, n: usize, _active: usize, area: Rect) -> Vec<Rect> {
        let mut out = Vec::with_capacity(n);
        let mut rest = area;
        let r = self.ratio;
        for i in 0..n {
            if i + 1 == n {
                out.push(rest);
                break;
            }
            // The window's part is first (left, top) or, turning round a
            // spiral, last (right, bottom) every other time across and down.
            let last = self.spiral && (i / 2) % 2 == 1;
            let (part, left) = if self.across(i) {
                let w = rest.w * r;
                if last {
                    (
                        Rect::new(rest.x + rest.w - w, rest.y, w, rest.h),
                        Rect::new(rest.x, rest.y, rest.w - w, rest.h),
                    )
                } else {
                    (
                        Rect::new(rest.x, rest.y, w, rest.h),
                        Rect::new(rest.x + w, rest.y, rest.w - w, rest.h),
                    )
                }
            } else {
                let h = rest.h * r;
                if last {
                    (
                        Rect::new(rest.x, rest.y + rest.h - h, rest.w, h),
                        Rect::new(rest.x, rest.y, rest.w, rest.h - h),
                    )
                } else {
                    (
                        Rect::new(rest.x, rest.y, rest.w, h),
                        Rect::new(rest.x, rest.y + h, rest.w, rest.h - h),
                    )
                }
            };
            out.push(part);
            rest = left;
        }
        out
    }

    fn set_params(&mut self, params: &LayoutParams) {
        if self.seen != Some(params.split_ratio) {
            self.ratio = ratio(params.split_ratio);
            self.seen = Some(params.split_ratio);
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
            Message::Rotate => {
                self.across_first = !self.across_first;
                true
            }
            _ => false,
        }
    }

    fn share(&self, index: usize, n: usize, across: bool) -> Option<f64> {
        if n < 2 {
            return None;
        }
        if index + 1 < n {
            (self.across(index) == across).then_some(self.ratio)
        } else {
            (self.across(index - 1) == across).then_some(1.0 - self.ratio)
        }
    }

    fn set_share(&mut self, index: usize, n: usize, across: bool, value: f64) -> bool {
        let Some(_) = self.share(index, n, across) else {
            return false;
        };
        let new = ratio(if index + 1 < n { value } else { 1.0 - value });
        let changed = (new - self.ratio).abs() > 1e-9;
        self.ratio = new;
        changed
    }

    fn info(&self, info: &mut LayoutInfo) {
        info.ratio = Some(self.ratio);
    }

    fn saved(&self) -> Option<String> {
        Some(format!("{},{}", self.ratio, u8::from(self.across_first)))
    }

    fn restore(&mut self, saved: &str) {
        let Some((r, across)) = saved.split_once(',') else {
            return;
        };
        if let Ok(r) = r.parse::<f64>()
            && r.is_finite()
        {
            self.ratio = ratio(r);
            self.across_first = across != "0";
        }
    }
}
