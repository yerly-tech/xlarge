//! How deep and how large a value is, and its text under the string cap.

use super::*;

use std::time::Duration;

use rhai::{Array, Dynamic, EvalAltResult, ImmutableString, Map, NativeCallContext, Position};

use xlarge_platform::error::Result;

/// How far `measure` and text formatting follow a value. Past this the value
/// is treated as already over every cap.
const MEASURE_DEPTH: usize = 32;

pub(super) fn memory_outcome(mut log: Vec<String>, elapsed: Duration) -> Result<Outcome> {
    log.push("scripts.too_much_memory".to_string());
    Ok(Outcome {
        answer: serde_json::json!({ "code": "scripts.too_much_memory" }),
        log,
        ended: Ended::Memory,
        elapsed,
        waits: 0,
    })
}

pub(super) fn depth_outcome(
    mut log: Vec<String>,
    elapsed: Duration,
    _stop: Walk,
) -> Result<Outcome> {
    log.push("scripts.too_deep".to_string());
    Ok(Outcome {
        answer: serde_json::json!({ "code": "scripts.too_deep" }),
        log,
        ended: Ended::Depth,
        elapsed,
        waits: 0,
    })
}

/// A walk went past the depth cap. A script cannot build a value that
/// contains itself: capturing closures are off and `curry` is not a script
/// word (measured on rhai 1.27.0).
pub(super) enum Walk {
    Depth,
}

pub(super) fn too_deep(_stop: Walk) -> Box<EvalAltResult> {
    Box::new(EvalAltResult::ErrorStackOverflow(Position::NONE))
}

/// `Some` when `value` nests past `limit`.
///
/// The walk itself never goes past `limit`, so it cannot overflow the stack
/// it is trying to protect.
pub(super) fn exceeds(value: &Dynamic, depth: usize, limit: usize) -> Option<Walk> {
    if depth > limit {
        return Some(Walk::Depth);
    }
    if let Ok(array) = value.as_array_ref() {
        for item in array.iter() {
            if let Some(stop) = exceeds(item, depth + 1, limit) {
                return Some(stop);
            }
        }
        return None;
    }
    if let Ok(map) = value.as_map_ref() {
        for item in map.values() {
            if let Some(stop) = exceeds(item, depth + 1, limit) {
                return Some(stop);
            }
        }
        return None;
    }
    if let Some(fp) = value.read_lock::<rhai::FnPtr>() {
        for item in fp.iter_curry() {
            if let Some(stop) = exceeds(item, depth + 1, limit) {
                return Some(stop);
            }
        }
    }
    None
}

pub(super) fn depth_cap() -> usize {
    run_limits().depth
}

/// Refuse when `array`, read as a root, nests past the run's depth cap.
/// The walk stops at the cap, so a value already far past it cannot overflow
/// this check.
pub(super) fn cap_array(array: &Array) -> std::result::Result<(), Box<EvalAltResult>> {
    let limit = depth_cap();
    if array.iter().any(|item| exceeds(item, 1, limit).is_some()) {
        Err(too_deep(Walk::Depth))
    } else {
        Ok(())
    }
}

pub(super) fn cap_map(map: &Map) -> std::result::Result<(), Box<EvalAltResult>> {
    let limit = depth_cap();
    if map.values().any(|item| exceeds(item, 1, limit).is_some()) {
        Err(too_deep(Walk::Depth))
    } else {
        Ok(())
    }
}

/// Refuse when placing `value` one level down would pass the cap.
pub(super) fn cap_placed(value: &Dynamic) -> std::result::Result<(), Box<EvalAltResult>> {
    if exceeds(value, 1, depth_cap()).is_some() {
        Err(too_deep(Walk::Depth))
    } else {
        Ok(())
    }
}

pub(super) fn measure(value: &Dynamic) -> (usize, usize, usize) {
    measure_at(value, 0)
}

fn measure_at(value: &Dynamic, depth: usize) -> (usize, usize, usize) {
    if depth > MEASURE_DEPTH {
        return (usize::MAX, usize::MAX, usize::MAX);
    }
    if let Ok(array) = value.as_array_ref() {
        measure_array_at(&array, depth)
    } else if let Ok(map) = value.as_map_ref() {
        measure_map_at(&map, depth)
    } else if let Ok(text) = value.as_immutable_string_ref() {
        (0, 0, text.len())
    } else if let Some(fp) = value.read_lock::<rhai::FnPtr>() {
        let mut arrays: usize = 0;
        let mut maps: usize = 0;
        let mut bytes = fp.fn_name().len();
        for curried in fp.iter_curry() {
            let (inner_arrays, inner_maps, inner_bytes) = measure_at(curried, depth + 1);
            arrays = arrays.saturating_add(inner_arrays);
            maps = maps.saturating_add(inner_maps);
            bytes = bytes.saturating_add(inner_bytes);
        }
        (arrays, maps, bytes)
    } else {
        (0, 0, 0)
    }
}

pub(super) fn measure_array(array: &Array) -> (usize, usize, usize) {
    measure_array_at(array, 0)
}

fn measure_array_at(array: &Array, depth: usize) -> (usize, usize, usize) {
    let mut arrays: usize = 0;
    let mut maps: usize = 0;
    let mut bytes: usize = 0;
    for value in array {
        arrays += 1;
        let (inner_arrays, inner_maps, inner_bytes) = measure_at(value, depth + 1);
        arrays = arrays.saturating_add(inner_arrays);
        maps = maps.saturating_add(inner_maps);
        bytes = bytes.saturating_add(inner_bytes);
    }
    (arrays, maps, bytes)
}

fn measure_map_at(map: &Map, depth: usize) -> (usize, usize, usize) {
    let mut arrays: usize = 0;
    let mut maps: usize = 0;
    let mut bytes: usize = 0;
    for (key, value) in map {
        maps += 1;
        bytes = bytes.saturating_add(key.len());
        let (inner_arrays, inner_maps, inner_bytes) = measure_at(value, depth + 1);
        arrays = arrays.saturating_add(inner_arrays);
        maps = maps.saturating_add(inner_maps);
        bytes = bytes.saturating_add(inner_bytes);
    }
    (arrays, maps, bytes)
}

pub(super) fn pad_array(
    ctx: NativeCallContext,
    array: &mut Array,
    len: i64,
    item: Dynamic,
) -> std::result::Result<(), Box<EvalAltResult>> {
    // A negative length is what Rhai's own pad ignores. Measured on rhai 1.27.0.
    let Ok(len) = usize::try_from(len) else {
        return Ok(());
    };
    if len <= array.len() {
        return Ok(());
    }
    cap_array(array)?;
    cap_placed(&item)?;
    let extra = len - array.len();
    let (arrays, maps, bytes) = measure_array(array);
    let (item_arrays, item_maps, item_bytes) = measure(&item);
    refuse(
        &ctx,
        arrays
            .saturating_add(extra)
            .saturating_add(item_arrays.saturating_mul(extra)),
        maps.saturating_add(item_maps.saturating_mul(extra)),
        bytes.saturating_add(item_bytes.saturating_mul(extra)),
    )?;
    array.resize(len, item);
    Ok(())
}

/// Text of a value, the same shape `print` of an array or a map would build.
/// Counting and writing share this so the cap is the text that would exist.
fn fmt_value(value: &Dynamic, out: &mut dyn std::fmt::Write, depth: usize) -> std::fmt::Result {
    if depth > MEASURE_DEPTH {
        return out.write_str("...");
    }
    if let Ok(array) = value.as_array_ref() {
        return fmt_array(&array, out, depth);
    }
    if let Ok(map) = value.as_map_ref() {
        return fmt_map(&map, out, depth);
    }
    if let Some(fp) = value.read_lock::<rhai::FnPtr>() {
        write!(out, "Fn(")?;
        write!(out, "{}", fp.fn_name())?;
        for curried in fp.iter_curry() {
            write!(out, ", ")?;
            fmt_value(curried, out, depth + 1)?;
        }
        return write!(out, ")");
    }
    write!(out, "{value:?}")
}

fn fmt_array(array: &Array, out: &mut dyn std::fmt::Write, depth: usize) -> std::fmt::Result {
    out.write_str("[")?;
    for (i, value) in array.iter().enumerate() {
        if i > 0 {
            out.write_str(", ")?;
        }
        fmt_value(value, out, depth + 1)?;
    }
    out.write_str("]")
}

fn fmt_map(map: &Map, out: &mut dyn std::fmt::Write, depth: usize) -> std::fmt::Result {
    out.write_str("#{")?;
    for (i, (key, value)) in map.iter().enumerate() {
        if i > 0 {
            out.write_str(", ")?;
        }
        write!(out, "{key:?}: ")?;
        fmt_value(value, out, depth + 1)?;
    }
    out.write_str("}")
}

struct Count(usize);

impl std::fmt::Write for Count {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.0 = self.0.saturating_add(text.len());
        if self.0 > STRING_MAX {
            Err(std::fmt::Error)
        } else {
            Ok(())
        }
    }
}

struct Capped<'a> {
    buf: &'a mut String,
    cap: usize,
}

impl std::fmt::Write for Capped<'_> {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        if self.cap > 0 && self.buf.len().saturating_add(text.len()) > self.cap {
            return Err(std::fmt::Error);
        }
        self.buf.push_str(text);
        Ok(())
    }
}

fn over_string(hard: bool) -> std::result::Result<ImmutableString, Box<EvalAltResult>> {
    OVER_STRING.with(|flag| flag.set(true));
    if hard {
        Err(too_large("Length of string"))
    } else {
        // Interpolation turns a `to_string` error into `Display` of the value,
        // which is the allocation this guard exists to avoid. A short string
        // and the flag stop the run on the next step, and at the end of it.
        Ok(ImmutableString::from(""))
    }
}

fn show_with(
    ctx: &NativeCallContext,
    hard: bool,
    mut write: impl FnMut(&mut dyn std::fmt::Write) -> std::fmt::Result,
) -> std::result::Result<ImmutableString, Box<EvalAltResult>> {
    let cap = ctx.engine().max_string_size();
    let mut count = Count(0);
    if write(&mut count).is_err() || (cap > 0 && count.0 > cap) {
        return over_string(hard);
    }
    let mut buf = String::new();
    let mut capped = Capped { buf: &mut buf, cap };
    if write(&mut capped).is_err() {
        return over_string(hard);
    }
    Ok(buf.into())
}

pub(super) fn print_array(
    ctx: NativeCallContext,
    array: &mut Array,
) -> std::result::Result<ImmutableString, Box<EvalAltResult>> {
    show_with(&ctx, true, |out| fmt_array(array, out, 0))
}

pub(super) fn to_string_array(
    ctx: NativeCallContext,
    array: &mut Array,
) -> std::result::Result<ImmutableString, Box<EvalAltResult>> {
    show_with(&ctx, false, |out| fmt_array(array, out, 0))
}

pub(super) fn debug_array(
    ctx: NativeCallContext,
    array: &mut Array,
) -> std::result::Result<ImmutableString, Box<EvalAltResult>> {
    show_with(&ctx, true, |out| fmt_array(array, out, 0))
}

pub(super) fn to_debug_array(
    ctx: NativeCallContext,
    array: &mut Array,
) -> std::result::Result<ImmutableString, Box<EvalAltResult>> {
    show_with(&ctx, false, |out| fmt_array(array, out, 0))
}

pub(super) fn print_map(
    ctx: NativeCallContext,
    map: &mut Map,
) -> std::result::Result<ImmutableString, Box<EvalAltResult>> {
    show_with(&ctx, true, |out| fmt_map(map, out, 0))
}

pub(super) fn to_string_map(
    ctx: NativeCallContext,
    map: &mut Map,
) -> std::result::Result<ImmutableString, Box<EvalAltResult>> {
    show_with(&ctx, false, |out| fmt_map(map, out, 0))
}

pub(super) fn debug_map(
    ctx: NativeCallContext,
    map: &mut Map,
) -> std::result::Result<ImmutableString, Box<EvalAltResult>> {
    show_with(&ctx, true, |out| fmt_map(map, out, 0))
}

pub(super) fn to_debug_map(
    ctx: NativeCallContext,
    map: &mut Map,
) -> std::result::Result<ImmutableString, Box<EvalAltResult>> {
    show_with(&ctx, false, |out| fmt_map(map, out, 0))
}
