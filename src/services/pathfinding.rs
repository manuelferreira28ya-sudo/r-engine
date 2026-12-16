//! PathfindingService and its Paths (measured in a Roblox 0.747 playing client and its server, every case twice and alike on
//! both: tools/parity/probes/pathfinding.luau, pathfinding_compute.luau). The walk on flat ground is r-engine's own
//! (navigation.rs). Studio 0.750.0.7502041 server observations for successful routes: docs/engine.md "Pathfinding".
//! Unsupported computations still report themselves (Output `missing`) and answer NoPath, never a shortcut through a wall.
//!
//! - **CreatePath(agentParameters?)**: a new parentless Path each call, named "Instance", its Status NoPath, which nothing copies
//!   (instance.rs UNCOPIED). nil and none are no parameters; what is no dictionary is "Unable to cast string to
//!   Dictionary" (a table with an array part "Array"), then the table is converted as a bindable's is (lua/bindable.rs: "Invalid
//!   table key type used", "tables cannot be cyclic", "Max lua stack size reached"), and then the known entries cast in this order,
//!   whatever the table's: AgentCanJump, AgentCanClimb (bool: a number, or "true" and "false" in any case), PathSettings (a
//!   dictionary; its SupportPartialPath a bool), AgentRadius, AgentHeight (float: a bool, or a string that starts with a number: "5a"
//!   is taken), Costs (a dictionary of numbers and bools, the first other value in its keys' order "The cost for Water should be a
//!   number."), WaypointSpacing (float). Any other key is taken whatever it holds, and no value is out of range (0, -1, NaN).
//! - **ComputeAsync(start, finish)**, and the service's FindPathAsync, ComputeRawPathAsync and ComputeSmoothPathAsync (a Path of their
//!   own): the arguments cast last to first (nil "Argument 2 missing or nil"; a string of three parts or more between commas and
//!   semicolons is a Vector3), then points more than 3,000 studs apart raise "PathfindingService: path request is too long." (NaN is
//!   not), then a thread that cannot yield is refused. The call waits for the pathfinding job, which steps 10 times a second: a frame
//!   takes up what was asked since the last one after its wait(), spawn() and delay() resumptions ([`take_up`]), and the first step
//!   after that answers it, so a call made at a frame's start takes 1 to 6 frames, any other 2 to 7. Calls one step answers resume in
//!   the order they were made, at the frame's start before those resumptions (time() still reads the last frame's), and what they
//!   defer runs in the flush after them ([`answer`]).
//! - A Path has no waypoints before a computation and after one without a route: GetWaypoints and GetPointCoordinates answer a new
//!   empty table, CheckOcclusionAsync its cast argument's -1 at once. A successful computation gives a list of grounded Walk
//!   waypoints. Status changes silently. A bad argument or a request too long leaves the Path as it was.
//! - EmptyCutoff reads 0 and takes any value, keeping none.

mod navigation;

use std::{cell::{Cell, RefCell}, collections::BTreeMap, rc::Rc};

use mlua::prelude::*;

use navigation::{Agent, Obstruction, Route};
use super::{Behaviors, method, values};
use crate::{
    Engine, InstanceId, cost,
    instance as core,
    lua::{Args, Flow, Ret, bindable, convert::leading_number, instance_value, none, raise, raise_plain, shared_table::engine_work},
    scheduler::{IdleHook, Phase},
    value::Value,
    world::{self, camera::cast_name},
};

/// The furthest apart a request's points may be, in studs (measured: 3,000 is taken, the next float32 refused)
const REACH: f32 = 3000.0;
const TOO_LONG: &str = "PathfindingService: path request is too long.";
/// The seconds between the pathfinding job's steps (measured: the steps of a session keep to a 10 Hz grid, whose phase differs from
/// session to session; r-engine's is the game time's own)
const STEP: f64 = 0.1;

#[derive(Default)]
struct Path {
    agent: Agent,
    route: Route,
    blocked: Option<Obstruction>,
}

type Paths = Rc<RefCell<BTreeMap<InstanceId, Path>>>;

enum Answer {
    /// A service call makes a Path at resumption. ComputeAsync changes the existing one then.
    Computed { paths: Paths, target: Option<InstanceId>, route: Route },
    Occlusion(i32),
}

/// A thread waiting for its path
pub struct Request {
    pub thread: LuaThread,
    /// When the job's step that answers it is due, once a frame took it up ([`take_up`])
    pub due: Option<f64>,
    answer: Answer,
}

/// A frame's start (scheduler.rs heartbeat_timers, where a loopback run's answered calls resume): the requests a step of the job that
/// came due answers resume, in the order they were made; what they defer waits for the flush after the legacy resumptions. Measured
/// in a rendered client: the calls resume after the render step's PreRender handlers, before wait()'s resumptions and PreAnimation, and
/// a thread one defers runs after wait()'s. Nothing waiting: one compare.
pub(crate) fn answer(lua: &Lua, engine: &Rc<Engine>) -> LuaResult<()> {
    let answered: Vec<Request> = {
        let mut state = engine.state.borrow_mut();
        if state.sched.pathfinding.is_empty() {
            return Ok(());
        }
        let now = state.sched.now + 1e-6;
        let (ready, waiting) = std::mem::take(&mut state.sched.pathfinding).into_iter().partition(|request| request.due.is_some_and(|due| due <= now));
        state.sched.pathfinding = waiting;
        ready
    };
    if answered.is_empty() {
        return Ok(());
    }
    for request in answered {
        if !crate::scheduler::can_resume(engine, &request.thread) {
            continue;
        }
        let results = match request.answer {
            Answer::Computed { paths, target, route } => {
                let id = target.unwrap_or_else(|| new_path(engine, &paths, Agent::default()));
                if let Some(path) = paths.borrow_mut().get_mut(&id) {
                    let r = &engine.reflection;
                    let status = if route.points.is_empty() { "NoPath" } else { "Success" };
                    if let (Some(name), Some(item)) = (r.name_id("Status"), r.enum_item("PathStatus", status)) {
                        core::raw_set_silent(&mut engine.state.borrow_mut(), r, id, name, Value::EnumItem(item));
                    }
                    path.route = route;
                    path.blocked = None;
                }
                if target.is_none() { values([instance_value(lua, engine, id)?]) } else { none() }
            }
            Answer::Occlusion(index) => values([LuaValue::Number(index as f64)]),
        };
        crate::scheduler::charge_dispatch_to(lua, engine, &request.thread, crate::cost::RESUMED_DELAY, 0);
        crate::scheduler::resume_ready(lua, engine, &request.thread, results);
    }
    Ok(())
}

/// A frame takes up the requests made since the last one did, after its legacy resumptions and before PreAnimation (scheduler.rs): the
/// job's first step after this frame's time answers them. (Measured: a call made at wait()'s resumptions is answered 1 to 6 frames
/// later, one made at PreAnimation, PreSimulation, PostSimulation, task.wait's resumptions or Heartbeat 2 to 7.)
pub(crate) fn take_up(engine: &Engine) {
    let mut state = engine.state.borrow_mut();
    if state.sched.pathfinding.is_empty() {
        return;
    }
    let due = ((state.sched.now / STEP + 1e-6).floor() + 1.0) * STEP;
    for request in &mut state.sched.pathfinding {
        request.due.get_or_insert(due);
    }
}

/// A new Path, its Status NoPath
fn new_path(engine: &Engine, paths: &Paths, agent: Agent) -> InstanceId {
    let reflection = &engine.reflection;
    let class = reflection.class_id("Path").expect("data/reflection.json has Path");
    let mut state = engine.state.borrow_mut();
    let id = core::create_named(&mut state, reflection, class, "Instance");
    if let (Some(status), Some(item)) = (reflection.name_id("Status"), reflection.enum_item("PathStatus", "NoPath")) {
        core::raw_set_silent(&mut state, reflection, id, status, Value::EnumItem(item));
    }
    paths.borrow_mut().insert(id, Path { agent, ..Path::default() });
    id
}

/// A request's points and its wait: the call's yield
fn request(lua: &Lua, engine: &Engine, args: &Args, paths: &Paths, target: Option<InstanceId>, member: &str) -> Ret {
    let (finish, start) = (vector_argument(engine, args, 2)?, vector_argument(engine, args, 1)?);
    let [x, y, z] = [finish[0] - start[0], finish[1] - start[1], finish[2] - start[2]];
    if x * x + y * y + z * z > REACH * REACH {
        charge(engine, cost::PATH_TOO_LONG);
        return raise(TOO_LONG);
    }
    let thread = lua.current_thread();
    crate::lua::refuse_unyieldable(&thread, crate::lua::NOT_YIELDABLE)?;
    charge(engine, cost::PATH_REQUEST);
    // Take the snapshot at the call: unsupported requests still raise here in strict mode. The old
    // result stays visible until this call resumes, and a cancelled request publishes nothing.
    let agent = target.and_then(|id| paths.borrow().get(&id).map(|p| p.agent)).unwrap_or_default();
    let route = match member {
        "ComputeAsync" | "FindPathAsync" => navigation::compute(engine, agent, start.into(), finish.into()),
        _ => None,
    };
    if route.is_none() {
        engine.missing(lua, if target.is_some() { "Path" } else { "PathfindingService" }, member)?;
    }
    let answer = Answer::Computed { paths: paths.clone(), target, route: route.unwrap_or_default() };
    engine.state.borrow_mut().sched.pathfinding.push(Request { thread, due: None, answer });
    Err(Flow::Yield)
}

/// Charges `seconds` of a call's work beyond its price (cost.rs method)
fn charge(engine: &Engine, seconds: f64) {
    engine.state.borrow().sched.charge(seconds);
    crate::boundary::add_cost(seconds);
}

/// A Vector3 argument: a Vector3, or a string of three parts or more between commas and semicolons, each read as a number from its
/// start (0 where it starts with none: "a, b, c" is taken)
fn vector_argument(engine: &Engine, args: &Args, at: usize) -> Result<[f32; 3], Flow> {
    let value = args.get(at);
    if value.is_nil() {
        return raise(format!("Argument {at} missing or nil"));
    }
    if let Some(vector) = world::vector_arg(value) {
        return Ok([vector.x, vector.y, vector.z]);
    }
    if let LuaValue::String(text) = value {
        let bytes = text.as_bytes();
        let mut parts = bytes.split(|byte| matches!(byte, b',' | b';')).map(|part| leading_number(part).unwrap_or(0.0) as f32);
        if let (Some(x), Some(y), Some(z)) = (parts.next(), parts.next(), parts.next()) {
            return Ok([x, y, z]);
        }
    }
    raise(format!("Unable to cast {} to Vector3", cast_name(engine, value)))
}

/// A float, as agent parameters and ComputeRawPathAsync's distance are cast.
fn cast_float(engine: &Engine, value: &LuaValue) -> Result<f32, Flow> {
    match value {
        LuaValue::Number(n) => Ok(*n as f32),
        LuaValue::Integer(n) => Ok(*n as f32),
        LuaValue::Boolean(on) => Ok(u8::from(*on) as f32),
        LuaValue::String(text) => match leading_number(&text.as_bytes()) {
            Some(n) => Ok(n as f32),
            None => raise("Unable to cast string to float"),
        },
        other => raise(format!("Unable to cast {} to float", cast_name(engine, other))),
    }
}

/// CheckOcclusionAsync's index: a number or a bool, or a string that is a whole number an int holds (white space around it; "+5" is
/// refused)
fn cast_int(engine: &Engine, value: &LuaValue) -> Result<i32, Flow> {
    match value {
        LuaValue::Nil => raise("Argument 1 missing or nil"),
        LuaValue::Number(n) => Ok(*n as i32),
        LuaValue::Integer(n) => Ok(*n as i32),
        LuaValue::Boolean(on) => Ok(i32::from(*on)),
        LuaValue::String(text) => match text.to_str().ok().filter(|s| !s.contains('+'))
            .and_then(|s| s.trim_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']).parse::<i32>().ok()) {
            Some(n) => Ok(n),
            None => raise("Unable to cast string to int"),
        },
        other => raise(format!("Unable to cast {} to int", cast_name(engine, other))),
    }
}

/// A bool as an agent parameter is cast.
fn cast_bool(engine: &Engine, value: &LuaValue) -> Result<bool, Flow> {
    match value {
        LuaValue::Boolean(on) => Ok(*on),
        LuaValue::Number(n) => Ok(*n != 0.0),
        LuaValue::Integer(n) => Ok(*n != 0),
        LuaValue::String(text) if text.as_bytes().eq_ignore_ascii_case(b"true") => Ok(true),
        LuaValue::String(text) if text.as_bytes().eq_ignore_ascii_case(b"false") => Ok(false),
        other => raise(format!("Unable to cast {} to bool", cast_name(engine, other))),
    }
}

/// A dictionary: a table without an array part ("Unable to cast <value> to Dictionary"; an empty table is one)
fn cast_dictionary<'a>(engine: &Engine, value: &'a LuaValue) -> Result<&'a LuaTable, Flow> {
    match value {
        LuaValue::Table(table) if table.raw_len() == 0 => Ok(table),
        other => raise(format!("Unable to cast {} to Dictionary", cast_name(engine, other))),
    }
}

/// CreatePath's agentParameters, checked as a client casts them (the module's notes)
fn check_parameters(lua: &Lua, engine: &Engine, value: &LuaValue) -> Result<Agent, Flow> {
    let mut agent = Agent::default();
    if value.is_nil() {
        return Ok(agent);
    }
    let parameters = cast_dictionary(engine, value)?;
    match bindable::capture(lua, engine, value, HEIGHT, &mut bindable::Tally::default()) {
        Ok(sent) => charge(engine, cost::PATH_PARAMETERS + bindable::copy_price(&sent, false, &mut 0)),
        Err(refused) => return refused.raise(),
    }
    let entry = |name: &str| -> Result<Option<LuaValue>, Flow> {
        let value: LuaValue = parameters.raw_get(name)?;
        Ok(Some(value).filter(|value| !value.is_nil()))
    };
    // (a refusal costs more than another call's: cost.rs)
    let bool = |value: &LuaValue| cast_bool(engine, value).inspect_err(|_| charge(engine, cost::PATH_BOOL_REFUSED));
    let float = |value: &LuaValue| cast_float(engine, value).inspect_err(|_| charge(engine, cost::PATH_FLOAT_REFUSED));
    if let Some(value) = entry("AgentCanJump")? {
        agent.jump = bool(&value)?;
    }
    if let Some(value) = entry("AgentCanClimb")? {
        agent.unsupported = bool(&value)?;
    }
    if let Some(value) = entry("PathSettings")? {
        let partial: LuaValue = cast_dictionary(engine, &value)?.raw_get("SupportPartialPath")?;
        charge(engine, cost::PATH_SETTINGS);
        if !partial.is_nil() {
            agent.unsupported |= bool(&partial)?;
        }
    }
    if let Some(value) = entry("AgentRadius")? {
        agent.radius = float(&value)?;
    }
    if let Some(value) = entry("AgentHeight")? {
        agent.height = float(&value)?;
    }
    if let Some(value) = entry("Costs")? {
        let costs = cast_dictionary(engine, &value)?;
        charge(engine, cost::PATH_COSTS);
        let mut wrong: Option<Vec<u8>> = None;
        for pair in costs.pairs::<LuaValue, LuaValue>() {
            let (key, price) = pair?;
            agent.unsupported = true;
            charge(engine, cost::PATH_COST);
            if matches!(price, LuaValue::Number(_) | LuaValue::Integer(_) | LuaValue::Boolean(_)) {
                continue;
            }
            let key = match bindable::key_name(lua, engine, costs, &key) {
                Ok(key) => key,
                Err(refused) => return refused.raise(),
            };
            if wrong.as_ref().is_none_or(|held| key < *held) {
                wrong = Some(key);
            }
        }
        if let Some(key) = wrong {
            return raise_plain(format!("The cost for {} should be a number.", String::from_utf8_lossy(&key)));
        }
    }
    if let Some(value) = entry("WaypointSpacing")? {
        agent.spacing = float(&value)?;
    }
    Ok(agent)
}

/// The stack height a Dictionary argument's outermost table sits at ([`bindable::capture`])
const HEIGHT: usize = 2;

/// Return fresh arrays and real prelude PathWaypoint values (read-only, with their normal typeof
/// and equality). Construct them in the reader's VM, not the VM which asked for the path.
fn waypoints(lua: &Lua, engine: &Engine, paths: &Paths, id: InstanceId, coordinates: bool) -> Ret {
    let paths = paths.borrow();
    let points = paths.get(&id).map_or(&[][..], |p| p.route.points.as_slice());
    let result = lua.create_table_with_capacity(points.len(), 0)?;
    if !points.is_empty() {
        let make: LuaFunction = engine.prelude().exports.get("ProxyFromFields")?;
        let fields = lua.create_table_with_capacity(3, 0)?;
        engine_work(engine, || {
            for point in points {
                let p = point.position;
                let position = LuaValue::Vector(mlua::Vector::new(p.x, p.y, p.z));
                if coordinates {
                    result.raw_push(position)?;
                } else {
                    fields.raw_set(1, position)?;
                    // Field 2 defaults to Walk in PathWaypointLibrary.new.
                    fields.raw_set(3, engine.reflection.enum_item_info(point.material).name.as_ref())?;
                    result.raw_push(make.call::<LuaValue>(("PathWaypoint", &fields))?)?;
                }
            }
            Ok(())
        })?;
    }
    Ok(values([LuaValue::Table(result)]))
}

fn check(lua: &Lua, engine: &Engine, args: &Args, paths: &Paths, id: InstanceId) -> Ret {
    let start = cast_int(engine, args.get(1))?;
    let paths = paths.borrow();
    let Some(path) = paths.get(&id).filter(|path| !path.route.points.is_empty()) else {
        return Ok(values([LuaValue::Number(-1.0)]));
    };
    if start < 1 || start as usize > path.route.points.len() {
        return raise("Start point value is invalid");
    }
    let thread = lua.current_thread();
    crate::lua::refuse_unyieldable(&thread, crate::lua::NOT_YIELDABLE)?;
    let index = navigation::occlusion(engine, path.agent, &path.route, start as usize);
    if index.is_none() {
        engine.missing(lua, "Path", "CheckOcclusionAsync")?;
    }
    let answer = Answer::Occlusion(index.flatten().map_or(-1, |hit| hit.first as i32));
    engine.state.borrow_mut().sched.pathfinding.push(Request { thread, due: None, answer });
    Err(Flow::Yield)
}

/// Recheck only routes with a listener, at the same cadence as the path job. An obstruction
/// does not change Status or rewrite the saved route. See https://create.roblox.com/docs/reference/engine/classes/Path
fn monitor(engine: &Engine, paths: &Paths) {
    let (Some(blocked), Some(unblocked)) = (engine.reflection.name_id("Blocked"), engine.reflection.name_id("Unblocked")) else { return };
    let watched = move |engine: &Engine, id| {
        let state = engine.state.borrow();
        core::has_event_handlers(&state, id, blocked) || core::has_event_handlers(&state, id, unblocked)
    };
    let idle = paths.clone();
    let idle = IdleHook { idle: Rc::new(move |engine| !idle.borrow().iter().any(|(&id, p)| !p.route.points.is_empty() && watched(engine, id))), skipped: None };
    let paths = paths.clone();
    let next = Cell::new(0.0);
    engine.state.borrow_mut().sched.add_idle_hook(Phase::Heartbeat, Rc::new(move |_, engine, _| {
        if paths.borrow().is_empty() {
            return Ok(());
        }
        let now = engine.state.borrow().sched.now + 1e-6;
        if now < next.get() {
            return Ok(());
        }
        next.set(((now / STEP).floor() + 1.0) * STEP);
        for (&id, path) in paths.borrow_mut().iter_mut() {
            if path.route.points.is_empty() || !watched(engine, id) {
                continue;
            }
            let Some(obstruction) = navigation::occlusion(engine, path.agent, &path.route, 1) else { continue };
            if path.blocked != obstruction {
                let mut state = engine.state.borrow_mut();
                if let Some(hit) = path.blocked {
                    core::fire_event(&mut state, id, unblocked, vec![Value::Number(hit.last as f64)]);
                }
                if let Some(hit) = obstruction {
                    core::fire_event(&mut state, id, blocked, vec![Value::Number(hit.first as f64)]);
                }
                path.blocked = obstruction;
            }
        }
        Ok(())
    }), idle);
}

pub(super) fn install(engine: &Rc<Engine>, behaviors: &mut Behaviors) {
    let reflection = engine.reflection.clone();
    let mut add = |class: &str, member: &str, function: super::MethodFn| {
        if let (Some(class), Some(member)) = (reflection.class_id(class), reflection.name_id(member)) {
            behaviors.add_method(class, member, function);
        }
    };
    let paths = Paths::default();
    let freed = paths.clone();
    engine.hooks.borrow_mut().instance_freed.push(Box::new(move |_, id| {
        freed.borrow_mut().remove(&id);
    }));
    monitor(engine, &paths);
    let create = paths.clone();
    add("PathfindingService", "CreatePath", method(move |lua, engine, _, args| {
        let agent = check_parameters(lua, engine, args.get(1))?;
        Ok(values([instance_value(lua, engine, new_path(engine, &create, agent))?]))
    }));
    for member in ["FindPathAsync", "ComputeRawPathAsync", "ComputeSmoothPathAsync"] {
        let paths = paths.clone();
        add("PathfindingService", member, method(move |lua, engine, _, args| {
            if member != "FindPathAsync" {
                match args.get(3) {
                    LuaValue::Nil => return raise("Argument 3 missing or nil"),
                    distance => cast_float(engine, distance)?,
                };
            }
            request(lua, engine, args, &paths, None, member)
        }));
    }
    let compute = paths.clone();
    add("Path", "ComputeAsync", method(move |lua, engine, id, args| request(lua, engine, args, &compute, Some(id), "ComputeAsync")));
    for member in ["GetWaypoints", "GetPointCoordinates"] {
        let paths = paths.clone();
        add("Path", member, method(move |lua, engine, id, _| waypoints(lua, engine, &paths, id, member == "GetPointCoordinates")));
    }
    add("Path", "CheckOcclusionAsync", method(move |lua, engine, id, args| check(lua, engine, args, &paths, id)));
    // (the service's, where another service raises "cannot be cloned")
    add("PathfindingService", "Clone", method(|_, _, _, _| Ok(values([LuaValue::Nil]))));
    if let (Some(service), Some(cutoff)) = (reflection.class_id("PathfindingService"), reflection.name_id("EmptyCutoff")) {
        behaviors.add_setter(service, cutoff, Rc::new(|_, _, _, _| Ok(())));
    }
}
