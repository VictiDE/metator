//! What a scripted `arrange` costs against the Rust layout (run with
//! `cargo test --test script -- --ignored --nocapture cost`).

use std::time::Instant;

use metator::geom::Rect;
use metator::layout::{self, Kind, LayoutParams};

use super::{attach, scripts, w};

#[test]
#[ignore]
fn cost_of_arranging_twenty_windows() {
    let s = scripts(&[
        ("grid", super::grid::GRID),
        ("centred", include_str!("../../scripts/examples/centred-master.luau")),
    ]);
    let params = LayoutParams::default();
    let rounds = 2000;
    let mut report = Vec::new();
    for (name, kind) in [
        ("grid (Rust)", Kind::Grid),
        ("master-stack (Rust)", Kind::MasterStack),
        ("script-grid (Luau)", Kind::script("script-grid")),
        ("centred-master (Luau)", Kind::script("centred-master")),
    ] {
        let mut l = layout::make(kind, &params);
        attach(l.as_mut(), &s);
        for i in 1..=20 {
            l.insert(w(i));
        }
        let t0 = Instant::now();
        for i in 0..rounds {
            // A new area each time: nothing is kept from the last call.
            let area = Rect::new(0.0, 0.0, 1920.0 + (i % 97) as f64, 1080.0);
            std::hint::black_box(l.arrange(area, 0.0));
        }
        let per = t0.elapsed().as_secs_f64() * 1e6 / rounds as f64;
        report.push(format!("{name}: {per:.1} µs per arrange of 20 windows"));
        // The same input again: kept, no call.
        let area = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        l.arrange(area, 0.0);
        let t0 = Instant::now();
        for _ in 0..rounds {
            std::hint::black_box(l.arrange(area, 0.0));
        }
        let per = t0.elapsed().as_secs_f64() * 1e6 / rounds as f64;
        report.push(format!("{name}, unchanged input: {per:.1} µs"));
    }
    println!("{}", report.join("\n"));
}
