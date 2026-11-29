//! What crosses between metator and a script: plain data, as JSON values
//! on metator's side and tables on the script's. Nothing else crosses: a
//! script never holds a reference into the model, and what it returns is
//! read as data and checked.
//!
//! - A table whose keys are 1..n is a list; any other table an object
//!   (number keys become their decimal text); an empty table is an empty
//!   object (readers take it as an empty list too, [`list`]).
//! - Numbers that are not finite come back as the strings `"nan"`, `"inf"`
//!   and `"-inf"`, so that a check can say what was wrong.
//! - Functions, threads, userdata and buffers cannot be data: an error.
//! - Depth and size are bounded ([`MAX_DEPTH`], [`MAX_NODES`]): a script
//!   cannot hand back a structure that costs metator more than it costs it.

use mlua::{Lua, Table, Value as Lua_};
use serde_json::{Map, Number, Value};

/// How deep tables may nest.
pub const MAX_DEPTH: usize = 24;
/// How many values (tables, numbers, strings...) one conversion may carry.
pub const MAX_NODES: usize = 200_000;

/// A Lua value as JSON.
pub fn from_lua(value: &Lua_) -> Result<Value, String> {
    let mut nodes = 0;
    convert(value, 0, &mut nodes)
}

fn number(n: f64) -> Value {
    if n.is_finite() {
        // Whole numbers as integers, so window ids read back exactly.
        if n.fract() == 0.0 && n.abs() < 9.0e15 {
            return Value::Number(Number::from(n as i64));
        }
        Number::from_f64(n).map_or(Value::Null, Value::Number)
    } else if n.is_nan() {
        Value::String("nan".into())
    } else if n > 0.0 {
        Value::String("inf".into())
    } else {
        Value::String("-inf".into())
    }
}

fn convert(value: &Lua_, depth: usize, nodes: &mut usize) -> Result<Value, String> {
    *nodes += 1;
    if *nodes > MAX_NODES {
        return Err(format!("more than {MAX_NODES} values"));
    }
    Ok(match value {
        Lua_::Nil => Value::Null,
        Lua_::Boolean(b) => Value::Bool(*b),
        Lua_::Integer(i) => Value::Number(Number::from(*i)),
        Lua_::Number(n) => number(*n),
        Lua_::String(s) => Value::String(s.to_string_lossy()),
        Lua_::Table(t) => {
            if depth >= MAX_DEPTH {
                return Err(format!("tables nested more than {MAX_DEPTH} deep"));
            }
            table(t, depth, nodes)?
        }
        Lua_::Vector(v) => Value::Array(vec![number(v.x().into()), number(v.y().into()), number(v.z().into())]),
        other => return Err(format!("a {} is not data", other.type_name())),
    })
}

fn table(t: &Table, depth: usize, nodes: &mut usize) -> Result<Value, String> {
    let len = t.raw_len();
    let mut entries: Vec<(Value, Value)> = Vec::new();
    let mut count = 0usize;
    for pair in t.pairs::<Lua_, Lua_>() {
        let (k, v) = pair.map_err(|e| e.to_string())?;
        count += 1;
        if count > MAX_NODES {
            return Err(format!("more than {MAX_NODES} values"));
        }
        let key = match &k {
            Lua_::String(s) => Value::String(s.to_string_lossy()),
            Lua_::Integer(i) => Value::Number(Number::from(*i)),
            Lua_::Number(n) => number(*n),
            Lua_::Boolean(b) => Value::String(b.to_string()),
            other => return Err(format!("a {} cannot be a key of data", other.type_name())),
        };
        entries.push((key, convert(&v, depth + 1, nodes)?));
    }
    // A sequence 1..n is a list.
    if len > 0 && count == len {
        let mut list = vec![Value::Null; len];
        let mut filled = 0;
        for (k, v) in &entries {
            if let Some(i) = k.as_u64().filter(|&i| i >= 1 && (i as usize) <= len) {
                list[i as usize - 1] = v.clone();
                filled += 1;
            }
        }
        if filled == len {
            return Ok(Value::Array(list));
        }
    }
    let mut map = Map::new();
    for (k, v) in entries {
        let key = match k {
            Value::String(s) => s,
            other => other.to_string().trim_matches('"').to_owned(),
        };
        map.insert(key, v);
    }
    Ok(Value::Object(map))
}

/// JSON as a Lua value; with `frozen`, every table is read-only (a
/// snapshot a script may read and not change).
pub fn to_lua(lua: &Lua, value: &Value, frozen: bool) -> mlua::Result<Lua_> {
    Ok(match value {
        Value::Null => Lua_::Nil,
        Value::Bool(b) => Lua_::Boolean(*b),
        Value::Number(n) => Lua_::Number(n.as_f64().unwrap_or(0.0)),
        Value::String(s) => Lua_::String(lua.create_string(s)?),
        Value::Array(_) | Value::Object(_) => Lua_::Table(table_of(lua, value, frozen)?),
    })
}

/// A table for a list or an object. Plain values are pushed as they are
/// (a number, a string), not held as Lua values first: what a layout's
/// `ctx` costs is mostly this.
fn table_of(lua: &Lua, value: &Value, frozen: bool) -> mlua::Result<Table> {
    fn set<K: mlua::IntoLua>(lua: &Lua, t: &Table, k: K, v: &Value, frozen: bool) -> mlua::Result<()> {
        match v {
            Value::Null => Ok(()),
            Value::Bool(b) => t.raw_set(k, *b),
            Value::Number(n) => t.raw_set(k, n.as_f64().unwrap_or(0.0)),
            Value::String(s) => t.raw_set(k, s.as_str()),
            Value::Array(_) | Value::Object(_) => t.raw_set(k, table_of(lua, v, frozen)?),
        }
    }
    let t = match value {
        Value::Array(list) => {
            let t = lua.create_table_with_capacity(list.len(), 0)?;
            for (i, v) in list.iter().enumerate() {
                set(lua, &t, i + 1, v, frozen)?;
            }
            t
        }
        Value::Object(map) => {
            let t = lua.create_table_with_capacity(0, map.len())?;
            for (k, v) in map {
                set(lua, &t, k.as_str(), v, frozen)?;
            }
            t
        }
        _ => lua.create_table()?,
    };
    if frozen {
        t.set_readonly(true);
    }
    Ok(t)
}

/// A value read as a list: a JSON list, an empty object (an empty table),
/// or an object whose keys are 1..n (a table that mixes a list with
/// fields, read for its list part).
pub fn list(value: &Value) -> Option<Vec<&Value>> {
    match value {
        Value::Array(items) => Some(items.iter().collect()),
        Value::Object(map) => {
            let mut out = Vec::new();
            for i in 1.. {
                match map.get(&i.to_string()) {
                    Some(v) => out.push(v),
                    None => break,
                }
            }
            (!out.is_empty() || map.is_empty()).then_some(out)
        }
        _ => None,
    }
}

/// A number, if the value is one (and finite).
pub fn num(value: &Value) -> Option<f64> {
    value.as_f64().filter(|n| n.is_finite())
}

/// A window id, if the value names one.
pub fn id(value: &Value) -> Option<u64> {
    match value {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_f64().filter(|f| *f >= 0.0 && f.fract() == 0.0).map(|f| f as u64)),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}
