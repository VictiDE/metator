//! What a scripted layout's `arrange` returned, read and made safe.
//!
//! [`parse`] reads the shape: a list of rectangles (`{x=, y=, w=, h=}` or
//! `{x, y, w, h}`), one per window in the layout's order, or a table with
//! that list as `rects` and optionally `hidden` and `raised` (lists of
//! window ids) and `tabs` (lists of window ids shown as tabs together). A
//! result that is not that at all is an error (the call failed); a
//! rectangle that is missing or not four finite numbers is left for the
//! fallback to fill, with a warning.
//!
//! [`clamp`] makes a rectangle usable: at least the window's minimum size
//! (and 1 × 1), at most the area, inside the area. Whatever it changes it
//! says. Every output of the two is finite and inside the area, whatever
//! the input: `tests/script/validate.rs` throws garbage at them.

use serde_json::Value;

use crate::geom::{Rect, Size};

use super::data;

/// What `arrange` said, read.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Parsed {
    /// One per window, in order; `None` where the result had nothing
    /// usable.
    pub rects: Vec<Option<Rect>>,
    /// Indices (in the window order) of the windows to hide.
    pub hidden: Vec<usize>,
    /// Indices of the windows drawn above the other tiled ones, bottom to
    /// top.
    pub raised: Vec<usize>,
    /// Groups of indices shown as tabs together (two or more each, a
    /// window in one group at most).
    pub tabs: Vec<Vec<usize>>,
    pub warnings: Vec<String>,
}

/// The rectangle a value describes, if it is four finite numbers.
pub fn rect(value: &Value) -> Result<Rect, String> {
    let field = |name: &str, at: usize| -> Option<&Value> {
        match value {
            Value::Object(map) => map.get(name).or_else(|| map.get(&(at + 1).to_string())),
            Value::Array(items) => items.get(at),
            _ => None,
        }
    };
    if !matches!(value, Value::Object(_) | Value::Array(_)) {
        return Err(format!("a {} is not a rectangle", kind(value)));
    }
    let mut out = [0.0; 4];
    for (i, name) in ["x", "y", "w", "h"].into_iter().enumerate() {
        let v = field(name, i).ok_or_else(|| format!("{name} is missing"))?;
        out[i] = match v {
            Value::Number(_) => data::num(v).ok_or_else(|| format!("{name} is not a finite number"))?,
            Value::String(s) if matches!(s.as_str(), "nan" | "inf" | "-inf") => {
                return Err(format!("{name} is {s}"));
            }
            other => return Err(format!("{name} is a {}, not a number", kind(other))),
        };
    }
    Ok(Rect::new(out[0], out[1], out[2], out[3]))
}

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "nil",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) | Value::Object(_) => "table",
    }
}

/// Reads `arrange`'s result for windows `ids` (in the layout's order).
pub fn parse(result: &Value, ids: &[u64]) -> Result<Parsed, String> {
    let fields = match result {
        Value::Object(map) if map.contains_key("rects") => Some(map),
        _ => None,
    };
    let rects = match fields {
        Some(map) => {
            data::list(&map["rects"]).ok_or_else(|| format!("rects is a {}, not a list", kind(&map["rects"])))?
        }
        None => data::list(result).ok_or_else(|| {
            format!(
                "arrange returned a {}, not a list of rectangles (or a table with rects)",
                kind(result)
            )
        })?,
    };
    let mut out = Parsed::default();
    for (i, id) in ids.iter().enumerate() {
        match rects.get(i) {
            Some(v) => match rect(v) {
                Ok(r) => out.rects.push(Some(r)),
                Err(e) => {
                    out.warnings.push(format!("rectangle {} (window {id}): {e}", i + 1));
                    out.rects.push(None);
                }
            },
            None => out.rects.push(None),
        }
    }
    if rects.len() < ids.len() {
        out.warnings.push(format!(
            "{} rectangles for {} windows: the rest are placed by the fallback",
            rects.len(),
            ids.len()
        ));
    } else if rects.len() > ids.len() {
        out.warnings.push(format!(
            "{} rectangles for {} windows: the extra ones are ignored",
            rects.len(),
            ids.len()
        ));
    }
    let Some(map) = fields else {
        return Ok(out);
    };
    let index_list = |name: &str, out: &mut Parsed| -> Vec<usize> {
        let Some(v) = map.get(name) else {
            return Vec::new();
        };
        let Some(items) = data::list(v) else {
            out.warnings
                .push(format!("{name} is a {}, not a list of window ids", kind(v)));
            return Vec::new();
        };
        let mut found = Vec::new();
        for item in items {
            match data::id(item).and_then(|id| ids.iter().position(|&w| w == id)) {
                Some(i) if !found.contains(&i) => found.push(i),
                Some(_) => {}
                None => out
                    .warnings
                    .push(format!("{name}: {item} is not a window of this layout")),
            }
        }
        found
    };
    out.hidden = index_list("hidden", &mut out);
    out.raised = index_list("raised", &mut out);
    if let Some(v) = map.get("tabs") {
        match data::list(v) {
            Some(groups) => {
                let mut taken: Vec<usize> = Vec::new();
                for group in groups {
                    let Some(items) = data::list(group) else {
                        out.warnings
                            .push(format!("tabs: a {} is not a list of window ids", kind(group)));
                        continue;
                    };
                    let mut members = Vec::new();
                    for item in items {
                        match data::id(item).and_then(|id| ids.iter().position(|&w| w == id)) {
                            Some(i) if !taken.contains(&i) && !members.contains(&i) => members.push(i),
                            Some(_) => out.warnings.push(format!("tabs: window {item} is in two groups")),
                            None => out
                                .warnings
                                .push(format!("tabs: {item} is not a window of this layout")),
                        }
                    }
                    if members.len() >= 2 {
                        taken.extend(&members);
                        out.tabs.push(members);
                    }
                }
            }
            None => out
                .warnings
                .push(format!("tabs is a {}, not a list of groups", kind(v))),
        }
    }
    Ok(out)
}

/// A rectangle made usable in `area` for a window whose minimum size is
/// `min` (0: none), and what was changed, if anything.
pub fn clamp(rect: Rect, area: Rect, min: Size) -> (Rect, Option<String>) {
    let finite = |v: f64, or: f64| if v.is_finite() { v } else { or };
    let area = Rect::new(
        finite(area.x, 0.0),
        finite(area.y, 0.0),
        finite(area.w, 1.0).max(1.0),
        finite(area.h, 1.0).max(1.0),
    );
    let mut why = Vec::new();
    let r = Rect::new(
        finite(rect.x, area.x),
        finite(rect.y, area.y),
        finite(rect.w, area.w),
        finite(rect.h, area.h),
    );
    let side = |v: f64, min: i32, max: f64, name: &str, why: &mut Vec<String>| -> f64 {
        let min = f64::from(min.max(1));
        let mut out = v;
        if out < min {
            if min > 1.0 {
                why.push(format!("{name} {v:.0} below the window's minimum {min:.0}"));
            } else {
                why.push(format!("{name} {v:.0} below 1"));
            }
            out = min;
        }
        if out > max {
            if min > max {
                why.push(format!(
                    "the window's minimum {name} {min:.0} is more than the area's {max:.0}"
                ));
            } else {
                why.push(format!("{name} {v:.0} more than the area's {max:.0}"));
            }
            out = max;
        }
        out
    };
    let w = side(r.w, min.w, area.w, "width", &mut why);
    let h = side(r.h, min.h, area.h, "height", &mut why);
    // (The upper bound never below the lower one, rounding included.)
    let x = r.x.clamp(area.x, (area.x + area.w - w).max(area.x));
    let y = r.y.clamp(area.y, (area.y + area.h - h).max(area.y));
    if (x - r.x).abs() > 0.5 || (y - r.y).abs() > 0.5 {
        why.push(format!(
            "({:.0}, {:.0}) outside the area, moved to ({x:.0}, {y:.0})",
            r.x, r.y
        ));
    }
    let out = Rect::new(x, y, w, h);
    (out, (!why.is_empty()).then(|| why.join("; ")))
}
