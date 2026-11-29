//! What a scripted layout returns, made safe: garbage thrown at the reader
//! and the clamp (as JSON from Rust, and as tables a script builds at
//! random), and the checks one by one.

use serde_json::{Map, Value, json};

use metator::geom::{Rect, Size};
use metator::layout::{self, Kind, LayoutParams};
use metator::script::validate::{clamp, parse};

use super::{Level, Rng, attach, inside, notices, scripts, w};

/// A random value, biased towards what an arrangement is made of.
fn garbage(rng: &mut Rng, depth: u32) -> Value {
    let keys = [
        "x", "y", "w", "h", "rects", "hidden", "raised", "tabs", "1", "2", "3", "id", "",
    ];
    match rng.below(if depth > 4 { 6 } else { 9 }) {
        0 => Value::Null,
        1 => json!(rng.below(2) == 0),
        2 => json!(rng.range(-1e7, 1e7)),
        3 => json!(rng.below(40)),
        4 => json!(["nan", "inf", "-inf", "x", ""][rng.below(5) as usize]),
        5 => json!(rng.range(-5.0, 2000.0)),
        6 | 7 => Value::Array((0..rng.below(8)).map(|_| garbage(rng, depth + 1)).collect()),
        _ => {
            let mut map = Map::new();
            for _ in 0..rng.below(7) {
                map.insert(
                    keys[rng.below(keys.len() as u64) as usize].into(),
                    garbage(rng, depth + 1),
                );
            }
            Value::Object(map)
        }
    }
}

#[test]
fn garbage_never_breaks_the_reader_and_every_rectangle_comes_out_inside() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut parsed = 0;
    for _ in 0..20_000 {
        let n = 1 + rng.below(8) as usize;
        let ids: Vec<u64> = (0..n as u64).map(|i| 10 + i).collect();
        let value = garbage(&mut rng, 0);
        let area = Rect::new(
            rng.range(-3000.0, 3000.0),
            rng.range(-3000.0, 3000.0),
            rng.range(0.0, 4000.0),
            rng.range(0.0, 3000.0),
        );
        let min = Size::new(rng.below(2000) as i32, rng.below(2000) as i32);
        let Ok(p) = parse(&value, &ids) else {
            continue;
        };
        parsed += 1;
        assert_eq!(p.rects.len(), n);
        assert!(p.hidden.iter().chain(&p.raised).all(|&i| i < n), "{value}");
        let mut seen = Vec::new();
        for group in &p.tabs {
            assert!(group.len() >= 2);
            for &i in group {
                assert!(i < n && !seen.contains(&i), "{value}: a window in two tab groups");
                seen.push(i);
            }
        }
        for r in p.rects.into_iter().flatten() {
            let (c, _) = clamp(r, area, min);
            let a = Rect::new(area.x, area.y, area.w.max(1.0), area.h.max(1.0));
            assert!(inside(c, a), "{r:?} in {area:?} with {min:?} gave {c:?}");
        }
    }
    assert!(parsed > 1000, "the generator makes enough readable results: {parsed}");
}

#[test]
fn the_clamp_keeps_rectangles_finite_inside_and_at_least_their_minimum() {
    let mut rng = Rng(77);
    for _ in 0..50_000 {
        let pick = |rng: &mut Rng| match rng.below(10) {
            0 => f64::NAN,
            1 => f64::INFINITY,
            2 => f64::NEG_INFINITY,
            3 => -1e12,
            _ => rng.range(-4000.0, 4000.0),
        };
        let r = Rect::new(pick(&mut rng), pick(&mut rng), pick(&mut rng), pick(&mut rng));
        let area = Rect::new(
            rng.range(-100.0, 100.0),
            rng.range(-100.0, 100.0),
            rng.range(1.0, 3000.0),
            rng.range(1.0, 2000.0),
        );
        let min = Size::new(rng.below(1500) as i32, rng.below(1500) as i32);
        let (c, why) = clamp(r, area, min);
        assert!(inside(c, area), "{r:?} → {c:?} in {area:?}");
        if f64::from(min.w) <= area.w {
            assert!(c.w >= f64::from(min.w.max(1)) - 1e-9, "{c:?} narrower than {min:?}");
        }
        if f64::from(min.h) <= area.h {
            assert!(c.h >= f64::from(min.h.max(1)) - 1e-9, "{c:?} lower than {min:?}");
        }
        if inside(r, area) && r.w >= f64::from(min.w.max(1)) && r.h >= f64::from(min.h.max(1)) {
            assert_eq!(c, r, "a good rectangle stays as it is");
            assert!(why.is_none());
        }
    }
}

#[test]
fn what_is_wrong_is_said() {
    let ids = [1, 2, 3];
    assert!(parse(&json!("rects"), &ids).is_err());
    assert!(parse(&json!(42), &ids).is_err());
    assert!(parse(&json!({"rects": 5}), &ids).is_err());
    let p = parse(
        &json!({
            "rects": [{"x": 0, "y": 0, "w": 10, "h": 10}, [1, 2, 3, "nan"], {"x": 0, "y": 0, "w": 1}],
            "hidden": [2, 9],
            "tabs": [[1, 2], [2, 3], [3]],
        }),
        &ids,
    )
    .unwrap();
    assert_eq!(p.rects[0], Some(Rect::new(0.0, 0.0, 10.0, 10.0)));
    assert_eq!(p.rects[1], None);
    assert_eq!(p.rects[2], None);
    assert_eq!(p.hidden, [1]);
    assert_eq!(p.tabs, [vec![0, 1]]);
    let all = p.warnings.join("\n");
    for expected in ["h is nan", "h is missing", "9 is not a window", "in two groups"] {
        assert!(all.contains(expected), "{expected}: {all}");
    }
    // Too many, too few.
    let four = Value::Array(vec![json!({"x": 0, "y": 0, "w": 1, "h": 1}); 4]);
    assert!(parse(&four, &ids).unwrap().warnings[0].contains("ignored"));
    assert!(parse(&json!([]), &ids).unwrap().warnings[0].contains("fallback"));
    let (_, why) = clamp(
        Rect::new(-50.0, 0.0, 100.0, 100.0),
        Rect::new(0.0, 0.0, 1000.0, 1000.0),
        Size::new(300, 0),
    );
    let why = why.unwrap();
    assert!(why.contains("minimum 300") && why.contains("outside the area"), "{why}");
}

/// A layout that returns whatever `math.random` makes of it: tables of
/// tables, NaN and infinities, strings, ids that are no window's.
const GARBAGE: &str = r#"
local function junk(depth)
    local r = math.random(1, 12)
    if r == 1 then return nil end
    if r == 2 then return 0/0 end
    if r == 3 then return 1/0 end
    if r == 4 then return -1/0 end
    if r == 5 then return "x" end
    if r == 6 then return math.random() > 0.5 end
    if r <= 8 or depth > 3 then return (math.random() - 0.3) * 5000 end
    local t = {}
    for i = 1, math.random(0, 6) do
        local k = ({"x", "y", "w", "h", "rects", "hidden", "raised", "tabs"})[math.random(1, 8)]
        if math.random() > 0.5 then t[i] = junk(depth + 1) else t[k] = junk(depth + 1) end
    end
    return t
end
metator.layout("garbage", {
    arrange = function(ctx)
        if math.random() < 0.3 then
            local out = {}
            for i = 1, ctx.count + math.random(-1, 1) do
                out[i] = { x = junk(3), y = junk(3), w = junk(3), h = junk(3) }
            end
            return { rects = out, hidden = { ctx.windows[1].id, 999 }, tabs = { { 1, 2 }, { ctx.windows[1].id } } }
        end
        return junk(0)
    end,
})
"#;

#[test]
fn a_layout_that_returns_garbage_never_puts_a_window_outside_its_area() {
    let s = scripts(&[("garbage", GARBAGE)]);
    let params = LayoutParams::default();
    let mut layout = layout::make(Kind::script("garbage"), &params);
    attach(layout.as_mut(), &s);
    let mut rng = Rng(5);
    for round in 0..600 {
        if round % 50 == 0 {
            // It fails often: enable it again so the garbage keeps coming.
            let _ = s.enable("garbage");
        }
        let n = 1 + rng.below(9);
        while layout.windows().len() < n as usize {
            layout.insert(w(100 + rng.below(1000)));
        }
        while layout.windows().len() > n as usize {
            let first = layout.windows()[0];
            layout.remove(first);
        }
        let area = Rect::new(
            rng.range(-500.0, 500.0),
            rng.range(-500.0, 500.0),
            rng.range(200.0, 3000.0),
            rng.range(200.0, 2000.0),
        );
        let a = layout.arrange(area, 0.0);
        assert_eq!(a.tiles.len(), layout.windows().len());
        for t in &a.tiles {
            assert!(inside(t.rect, area), "round {round}: {:?} outside {area:?}", t.rect);
        }
        for h in a.hidden.iter().chain(&a.raised) {
            assert!(layout.windows().contains(h));
        }
    }
    assert!(!notices(&s, Level::Warning).is_empty(), "what was changed is said");
}
