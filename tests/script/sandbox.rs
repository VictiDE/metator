//! The sandbox: what a script cannot reach, its memory cap, its budgets
//! (a loop that never ends is cut, by steps on any machine and by time),
//! errors kept to the script that made them, a script disabled after
//! failing again and again.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use metator::script::{Level, Scripts, Settings};

use super::{notices, scripts, settings};

fn eval(s: &Scripts, code: &str) -> Result<Value, String> {
    s.eval(code, &json!({})).map(|(v, _)| v)
}

#[test]
fn a_script_reaches_no_files_no_system_and_no_way_to_load_code() {
    let s = scripts(&[]);
    for name in [
        "io",
        "os",
        "debug",
        "require",
        "loadstring",
        "load",
        "dofile",
        "loadfile",
        "getfenv",
        "setfenv",
        "package",
    ] {
        assert_eq!(eval(&s, &format!("return {name}")), Ok(Value::Null), "{name} is there");
    }
    for name in [
        "string",
        "table",
        "math",
        "coroutine",
        "utf8",
        "bit32",
        "buffer",
        "metator",
    ] {
        assert_eq!(eval(&s, &format!("return type({name})")), Ok(json!("table")), "{name}");
    }
    // The libraries and metator's table are read-only.
    assert!(eval(&s, "string.upper = nil").is_err());
    assert!(eval(&s, "metator.focus = print").is_err());
    assert!(eval(&s, "table.insert = nil").is_err());
    // Its own globals are its own.
    assert_eq!(eval(&s, "x = 41; return x + 1"), Ok(json!(42)));
    // The same random numbers every time: the same inputs, the same outputs.
    let a = scripts(&[]);
    let b = scripts(&[]);
    let roll = "return {math.random(1000), math.random(1000), math.random(1000)}";
    assert_eq!(eval(&a, roll), eval(&b, roll));
}

#[test]
fn eval_is_off_unless_the_settings_turn_it_on() {
    let s = Scripts::from_texts(Settings::default(), &[]);
    let e = eval(&s, "return 1").unwrap_err();
    assert!(e.contains("eval is off"), "{e}");
}

/// The memory cap, alone: the time budgets are lifted for this test (a
/// minute a call, a minute a load), so that only the cap can stop these
/// scripts. With the default 100 ms a loaded machine (a load average of 40)
/// cut the call by time before it had allocated its 8 MB, and the test saw
/// "budget" where it wanted "memory". The steps budget stays: a cap that did
/// not work would end in a steps cut, not in a hang.
fn memory_only(memory: usize) -> Settings {
    Settings {
        memory,
        budget: Duration::from_secs(60),
        load_budget: Duration::from_secs(60),
        ..settings()
    }
}

#[test]
fn a_script_that_takes_too_much_memory_fails_alone() {
    let s = Scripts::from_texts(
        memory_only(8 << 20),
        &[
            (
                "hog",
                "local t = {}\nfor i = 1, 1e7 do t[i] = string.rep('x', 64) .. i end\n",
            ),
            ("fine", "metator.layout('fine-row', function(ctx) return {} end)\n"),
        ],
    );
    let list = s.list();
    assert_eq!(list[0]["name"], "hog");
    assert_eq!(list[0]["status"], "failed");
    assert!(list[0]["why"].as_str().unwrap().contains("memory"), "{list}");
    assert_eq!(list[1]["status"], "running");
    assert!(s.layouts().iter().any(|(n, _)| *n == "fine-row"));
    // A call that runs out is an error of that call; the VM goes on: with
    // many small strings, and with a few large ones (a handful of steps,
    // so no budget but the cap is anywhere near).
    let s = Scripts::from_texts(memory_only(8 << 20), &[]);
    for hog in [
        "local t = {} for i = 1, 1e7 do t[i] = string.rep('y', 100) .. i end",
        "local t = {} for i = 1, 64 do t[i] = string.rep('z', 1048576) .. i end",
    ] {
        let e = eval(&s, hog).unwrap_err();
        assert!(e.contains("memory"), "{hog}: {e}");
        assert_eq!(eval(&s, "return 1 + 1"), Ok(json!(2)));
    }
}

const SPIN: &str = "metator.layout('spin', {
    arrange = function(ctx)
        while true do end
    end,
})
metator.layout('escape', {
    arrange = function(ctx)
        while true do
            pcall(function() while true do end end)
        end
    end,
})
";

#[test]
fn a_loop_that_never_ends_is_cut_by_time_within_the_budget() {
    let s = Scripts::from_texts(
        Settings {
            budget: Duration::from_millis(50),
            steps: u64::MAX,
            max_failures: 100,
            ..settings()
        },
        &[("runaway", SPIN)],
    );
    for layout in ["spin", "escape"] {
        let t0 = Instant::now();
        assert_eq!(s.layout_call(layout, "arrange", vec![json!({})]), None);
        let took = t0.elapsed();
        // 50 ms, with room for a loaded machine.
        assert!(took < Duration::from_secs(2), "{layout}: cut after {took:?}");
        let errors = notices(&s, Level::Error);
        let e = &errors.last().expect("the cut is said").message;
        assert!(e.contains("longer than 50 ms"), "{e}");
        assert!(e.contains("runaway.luau:"), "where it was: {e}");
    }
}

#[test]
fn a_loop_that_never_ends_is_cut_by_steps_the_same_on_any_machine() {
    let s = Scripts::from_texts(
        Settings {
            budget: Duration::from_secs(60),
            steps: 100_000,
            ..settings()
        },
        &[("runaway", SPIN)],
    );
    let t0 = Instant::now();
    assert_eq!(s.layout_call("spin", "arrange", vec![json!({})]), None);
    assert!(t0.elapsed() < Duration::from_secs(5));
    let e = &notices(&s, Level::Error)[0].message;
    assert!(e.contains("100000 steps"), "{e}");
    assert!(e.contains("runaway.luau:3"), "{e}");
    // Counted in steps: the same loop is cut at the same place every time.
    let count = |steps| {
        let s = Scripts::from_texts(
            Settings {
                budget: Duration::from_secs(60),
                steps,
                ..settings()
            },
            &[],
        );
        let e = eval(&s, "metator.store.n = 0 while true do metator.store.n += 1 end").unwrap_err();
        assert!(e.contains("steps"), "{e}");
        eval(&s, "return metator.store.n").unwrap()
    };
    assert_eq!(count(50_000), count(50_000));
}

#[test]
fn slow_library_calls_and_coroutines_are_cut_too() {
    let s = Scripts::from_texts(
        Settings {
            budget: Duration::from_millis(100),
            ..settings()
        },
        &[],
    );
    // Pattern matching that backtracks for ever: the interrupt reaches
    // inside string matching.
    let t0 = Instant::now();
    let e = eval(&s, "return string.find(string.rep('a', 3000), '.-.-.-.-.-.-.-.-b')").unwrap_err();
    assert!(e.contains("cut off"), "{e}");
    assert!(t0.elapsed() < Duration::from_secs(3), "{:?}", t0.elapsed());
    let e = eval(&s, "local co = coroutine.wrap(function() while true do end end) co()").unwrap_err();
    assert!(e.contains("cut off"), "{e}");
    let e = eval(&s, "local function f() return f() + 1 end return f()").unwrap_err();
    assert!(e.contains("stack overflow"), "{e}");
    // And the VM is fine afterwards.
    assert_eq!(eval(&s, "return 'still here'"), Ok(json!("still here")));
}

#[test]
fn errors_name_the_file_and_line_and_stay_with_their_script() {
    let s = scripts(&[
        ("bad", "local x = 1\nerror('broken on purpose')\n"),
        ("typo", "metator.layot('x', {})\n"),
        ("args", "\n\nmetator.layout('Bad Name', function() end)\n"),
        (
            "good",
            "metator.layout('good-row', function(ctx)\n  local out = {}\n  for i, _ in ctx.windows do out[i] = {x = ctx.area.x, y = ctx.area.y, w = 10, h = 10} end\n  return out\nend)\n",
        ),
    ]);
    let list = s.list();
    let why = |i: usize| list[i]["why"].as_str().unwrap_or("").to_owned();
    assert!(why(0).contains("bad.luau:2: broken on purpose"), "{}", why(0));
    assert!(why(1).contains("typo.luau:1"), "{}", why(1));
    assert!(
        why(2).contains("args.luau:3") && why(2).contains("lowercase"),
        "{}",
        why(2)
    );
    assert_eq!(list[3]["status"], "running");
    assert!(
        s.layout_call(
            "good-row",
            "arrange",
            vec![json!({"windows": [{}], "area": {"x": 0, "y": 0}})]
        )
        .is_some()
    );
}

#[test]
fn a_script_that_keeps_failing_is_disabled_and_its_layout_falls_back() {
    let s = scripts(&[(
        "boom",
        "metator.layout('boom', function(ctx) error('no') end)\nmetator.on('focus-changed', function() end)\n",
    )]);
    assert!(s.layout_spec("boom").is_some());
    assert!(s.has_hooks());
    for _ in 0..3 {
        assert_eq!(s.layout_call("boom", "arrange", vec![json!({})]), None);
    }
    let disabled = notices(&s, Level::Disabled);
    assert_eq!(disabled.len(), 1, "said once");
    assert!(disabled[0].message.contains("3 failures in a row"), "{:?}", disabled[0]);
    assert!(disabled[0].message.contains("boom.luau:1: no"), "{:?}", disabled[0]);
    assert_eq!(s.list()[0]["status"], "disabled");
    assert!(
        s.layout_spec("boom").is_none(),
        "its layout is gone: the fallback places"
    );
    assert!(!s.has_hooks(), "and its hooks");
    // Enabled again, it is loaded again.
    s.enable("boom").unwrap();
    assert_eq!(s.list()[0]["status"], "running");
    assert!(s.layout_spec("boom").is_some());
}

#[test]
fn a_success_between_failures_starts_the_count_again() {
    let s = scripts(&[(
        "flaky",
        "metator.layout('flaky', function(ctx) if ctx.fail then error('now') end return {} end)\n",
    )]);
    for round in 0..5 {
        let _ = round;
        assert_eq!(s.layout_call("flaky", "arrange", vec![json!({"fail": true})]), None);
        assert_eq!(s.layout_call("flaky", "arrange", vec![json!({"fail": true})]), None);
        assert!(
            s.layout_call("flaky", "arrange", vec![json!({"fail": false})])
                .is_some()
        );
    }
    assert_eq!(s.list()[0]["status"], "running");
    assert_eq!(s.list()[0]["errors"], 10);
}

#[test]
fn the_context_a_script_gets_is_read_only() {
    let s = scripts(&[(
        "mut",
        "metator.layout('mutate', function(ctx) ctx.area.x = 5 return {} end)\nmetator.layout('copy', function(ctx) local a = table.clone(ctx.area) a.x = 5 return {a} end)\n",
    )]);
    assert_eq!(
        s.layout_call("mutate", "arrange", vec![json!({"area": {"x": 0}})]),
        None
    );
    assert!(notices(&s, Level::Error)[0].message.contains("readonly"));
    assert_eq!(
        s.layout_call("copy", "arrange", vec![json!({"area": {"x": 0}})]),
        Some(json!([{"x": 5}]))
    );
}

/// A script compiled to Luau bytecode, which Luau would run as it is,
/// unchecked: never loaded, nor evaluated, and the reason is said.
#[test]
fn a_script_of_bytecode_is_never_loaded() {
    let compiled = mlua::chunk::Compiler::new().compile("x = 1").unwrap();
    let mut texts = vec!["\u{6}\u{1}return 1".to_owned(), "x = 1\0".to_owned()];
    if let Ok(t) = String::from_utf8(compiled) {
        texts.push(t);
    }
    for text in &texts {
        let s = scripts(&[("bc", text)]);
        let list = s.list();
        let one = &list.as_array().unwrap()[0];
        assert_eq!(one["status"], "failed", "{one}");
        assert!(
            one["why"].as_str().unwrap().contains("compiled Luau (bytecode)"),
            "{one}"
        );
        let e = eval(&scripts(&[]), text).unwrap_err();
        assert!(e.contains("compiled Luau (bytecode)"), "{e}");
    }
    assert_eq!(eval(&scripts(&[]), "return 1"), Ok(serde_json::json!(1)));
}
