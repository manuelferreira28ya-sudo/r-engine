//! r-engine run --studio-tests: boot the place, then run its TestService registry on each VM.
//! This is an offline convenience of the runner, not an extra method visible to place scripts.

use std::rc::Rc;
use mlua::prelude::*;
use serde_json::{Value as Json, json};

use crate::{Emulator, Engine, launch, lua::{globals, stubs}};

#[derive(Debug, Clone)]
pub struct StudioTests {
    delay: f64,
    filter: Json,
    expected: Option<u64>,
}

pub(super) fn parse(args: &[String], record: bool, engine: &mut launch::Args) -> Result<Option<StudioTests>, String> {
    let flag = |name| args.iter().any(|arg| arg == name);
    if !flag("--studio-tests") {
        if flag("--test-filter") || flag("--test-delay") || flag("--expect-tests") {
            return Err("--test-filter, --test-delay and --expect-tests require --studio-tests".into());
        }
        return Ok(None);
    }
    if record || flag("--harness") {
        return Err("--studio-tests runs a place's own scripts with r-engine run, without --harness".into());
    }
    if engine.run_context.as_deref().is_some_and(|s| s != "loopback") || engine.mode.as_deref() != Some("play") || engine.studio == Some(false) {
        return Err("--studio-tests requires a Studio play session (--run-context loopback --mode play --studio true)".into());
    }
    engine.run_context = Some("loopback".into());
    let value = |name: &str| -> Result<Option<&str>, String> {
        let Some(index) = args.iter().position(|arg| arg == name) else { return Ok(None) };
        let Some(text) = args.get(index + 1).filter(|text| !text.starts_with("--")) else { return Err(format!("{name} needs a value")) };
        Ok(Some(text.as_str()))
    };
    let delay = value("--test-delay")?.unwrap_or("0.1").parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0).ok_or("--test-delay must be a non-negative number of seconds")?;
    let filter = match value("--test-filter")? {
        Some(spec) => {
            let text = if spec.trim_start().starts_with('{') { spec.to_owned() } else { std::fs::read_to_string(spec).map_err(|error| format!("--test-filter {spec}: {error}"))? };
            let filter: Json = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|error| format!("--test-filter: {error}"))?;
            let fields = filter.as_object().ok_or("--test-filter must be a JSON object")?;
            for (name, value) in fields {
                let valid = match name.as_str() {
                    "NamePattern" => value.is_string(),
                    "TestId" | "Suite" => value.as_str().is_some_and(|s| !s.is_empty()),
                    "IncludeTags" => value.as_array().is_some_and(|list| !list.is_empty() && list.iter().all(Json::is_string)),
                    _ => return Err(format!("--test-filter: unknown field {name}")),
                };
                if !valid { return Err(format!("--test-filter: invalid value for {name}")) }
            }
            filter
        }
        None => json!({}),
    };
    let expected = value("--expect-tests")?.map(|s| s.parse::<u64>().ok().filter(|n| *n > 0)
        .ok_or("--expect-tests requires a positive whole number")).transpose()?;
    Ok(Some(StudioTests { delay, filter, expected }))
}

pub(super) fn begin(lua: &Lua, engine: &Rc<Engine>, tests: &StudioTests) -> LuaResult<globals::Call> {
    let run = stubs::studio_test_runner(lua)?;
    let filter = lua.to_value_with(&tests.filter, super::context_options())?;
    globals::call(lua, engine, run, (tests.delay, filter).into_lua_multi(lua)?)
}

fn result(lua: &Lua, user: Option<f64>) -> LuaResult<Json> {
    let mut report = match stubs::studio_test_report(lua)? {
        Some(table) => lua.from_value::<Json>(LuaValue::Table(table))?,
        None => json!({ "status": "Pending" }),
    };
    report["side"] = json!(if user.is_some() { "client" } else { "server" });
    if let Some(id) = user {
        report["userId"] = json!(id as i64);
    }
    // Empty Luau tables would otherwise be objects when serialized.
    if let Some(cases) = report["cases"].as_array_mut() {
        for case in cases {
            if !case["failures"].is_array() { case["failures"] = json!([]); }
        }
    } else {
        report["cases"] = json!([]);
    }
    Ok(report)
}

pub(super) fn collect(emulator: &Emulator) -> LuaResult<Json> {
    let client = &emulator.engine;
    let (server, _) = client.peer_server().ok_or_else(|| LuaError::runtime("Studio tests need a loopback server"))?;
    let mut sides = vec![result(&server, None)?, result(&emulator.lua, Some(client.options.profile.identity.user_id()))?];
    for (lua, other) in client.other_clients() {
        sides.push(result(&lua, Some(other.options.profile.identity.user_id()))?);
    }
    let count = |key: &str| sides.iter().filter_map(|side| side[key].as_u64()).sum::<u64>();
    Ok(json!({
        "total": count("total"), "passed": count("passed"), "failed": count("failed"), "skipped": count("skipped"),
        "sides": sides,
    }))
}

pub(super) fn finish(report: &Json, options: &StudioTests, errors: usize, ran: &mut super::Ran) -> String {
    let sides = report["sides"].as_array().expect("collected sides");
    let (passed, failed, skipped) = (&report["passed"], &report["failed"], &report["skipped"]);
    let mismatch;
    let reason = if errors != 0 {
        Some("Studio test session recorded script errors. See output for the failing script")
    } else if sides.iter().any(|side| side["status"] == "Pending" || side["status"] == "Running") {
        Some("Studio tests did not finish on all sides. Increase --seconds and check --test-delay")
    } else if sides.iter().any(|side| side["registryChanged"] == true) {
        Some("The test registry changed after the run started. Increase --test-delay")
    } else if sides.iter().any(|side| side["lateCheck"] == true) {
        Some("A check ran outside its active test case. Wait for the check before returning")
    } else if failed != 0 {
        Some("One or more Studio tests failed")
    } else if let Some(expected) = options.expected && report["total"] != expected {
        mismatch = format!("Expected {expected} Studio tests across all sides, found {}", report["total"]);
        Some(mismatch.as_str())
    } else if passed == 0 {
        Some("No Studio tests passed. Check registration, --test-filter and --test-delay")
    } else { None };
    if let Some(message) = reason {
        if ran.code == 0 {
            ran.status = "error".into();
            ran.code = super::EXIT_RUN_ERROR;
        }
        ran.failure.get_or_insert_with(|| message.into());
    }
    format!("; Studio tests: {passed} passed, {failed} failed, {skipped} skipped")
}
