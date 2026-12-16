//! PathfindingService and its Paths (pathfinding.rs). Measured arguments and scheduling: tools/parity/probes/pathfinding.luau,
//! pathfinding_compute.luau. Grounded cases below include the synthetic Studio 0.750.0.7502041 server measurements.

use std::rc::Rc;

use mlua::prelude::*;

use crate::{
    Engine, Options, RunContext,
    lua::{self as engine_lua, globals::CallOutcome},
    scheduler,
};

fn play() -> Options {
    Options { mode: "play".into(), ..Options::default() }
}

fn server() -> Options {
    Options { mode: "play".into(), run_context: RunContext::Server, local_player: false, ..Options::default() }
}

/// Runs `source` as a script for `seconds` of game time, to its end: the output lines ("kind: message") and what the run used that
/// is not emulated ("member count"). A script error fails the test.
#[inline(never)]
fn run(options: Options, source: &str, seconds: f64) -> (Vec<String>, Vec<String>) {
    let engine = Engine::new(options).expect("engine");
    let lua = Lua::new();
    engine_lua::start(&lua, &engine).expect("start");
    let script = {
        let mut state = engine.state.borrow_mut();
        let class = engine.reflection.class_id("ModuleScript").unwrap();
        crate::instance::create_named(&mut state, &engine.reflection, class, "Test")
    };
    let env = engine_lua::modules::environment(&lua, &engine, script).expect("environment");
    let function = lua.load(source).set_name("=Test").set_environment(env).into_function().expect("compile");
    let call = engine_lua::globals::call(&lua, &engine, function, LuaMultiValue::new()).expect("call");
    if let CallOutcome::Failed(message, _) = call.outcome().unwrap() {
        panic!("test script failed: {message}");
    }
    let now = engine.state.borrow().sched.now;
    scheduler::run_until(&lua, &engine, now + seconds).unwrap();
    if let Err(message) = call.finish(&lua, &engine) {
        panic!("test script failed: {message}");
    }
    outcome(&engine)
}

fn outcome(engine: &Rc<Engine>) -> (Vec<String>, Vec<String>) {
    let state = engine.state.borrow();
    let lines = state.output.entries.iter().map(|e| format!("{}: {}", e.kind, e.message)).collect();
    let missing = state.output.unemulated().into_iter().map(|used| format!("{} {}", used.member, used.count)).collect();
    (lines, missing)
}

/// The test script ran to its end ("done" printed last), with no error on the way
#[track_caller]
fn done(lines: &[String]) {
    assert_eq!(lines.last().map(String::as_str), Some("print: done"), "{lines:?}");
    assert!(!lines.iter().any(|line| line.starts_with("error")), "{lines:?}");
}

/// CreatePath makes a Path on a client and on a server, its members those of a path not computed; its argument is cast as a client
/// casts it, the known entries in their own order; making one reports nothing.
#[test]
fn create_path_answers_a_path_and_checks_its_argument() {
    for options in [play(), server()] {
        let (lines, missing) = run(
            options,
            r##"
            local PS = game:GetService("PathfindingService")
            local p = PS:CreatePath({ AgentRadius = 2, AgentHeight = "5", AgentCanJump = "True", Costs = { Water = 20, Grass = true }, PathSettings = { SupportPartialPath = 1 }, Other = print })
            assert(p.ClassName == "Path" and p.Name == "Instance" and p.Parent == nil and p ~= PS:CreatePath())
            assert(p.Status == Enum.PathStatus.NoPath and p.status == p.Status)
            assert(#p:GetWaypoints() == 0 and p:GetWaypoints() ~= p:GetWaypoints() and #p:GetPointCoordinates() == 0)
            assert(p:CheckOcclusionAsync(1) == -1 and p:CheckOcclusionAsync(" -5 ") == -1 and p:CheckOcclusionAsync(true) == -1)
            local Calls = 0
            p.Blocked:Connect(function() Calls += 1 end)
            local function Fails(Want, F, ...)
                local Ok, Why = pcall(F, ...)
                assert(not Ok and Why == Want, `{Ok} {Why} (wanted {Want})`)
            end
            Fails("Argument 1 missing or nil", p.CheckOcclusionAsync, p)
            for _, Text in { "x", "", "1.5", "5a", "+5", "99999999999" } do
                Fails("Unable to cast string to int", p.CheckOcclusionAsync, p, Text)
            end
            Fails("Unable to assign property Status. Property is read only", function() p.Status = Enum.PathStatus.Success end)
            Fails('Unable to create an Instance of type "Path"', Instance.new, "Path")
            Fails('Unable to create an Instance of type "Path"', Instance.fromExisting, p)
            Fails("ResetPropertyToDefault() cannot be used on Path instances", p.ResetPropertyToDefault, p, "Status")
            Fails("Invalid argument to ResetPropertyToDefault(): Class Path has no property named `Nope`", p.ResetPropertyToDefault, p, "Nope")
            -- nothing copies one
            assert(p:Clone() == nil)
            local Folder = Instance.new("Folder")
            p.Parent = Folder
            Instance.new("Part").Parent = Folder
            local Copy = Folder:Clone()
            assert(#Copy:GetChildren() == 1 and Copy:FindFirstChildOfClass("Part"))

            local function Create(Want, Parameters)
                Fails(Want, PS.CreatePath, PS, Parameters)
            end
            Create("Unable to cast string to Dictionary", "a")
            Create("Unable to cast double to Dictionary", 1)
            Create("Unable to cast Instance to Dictionary", workspace)
            Create("Unable to cast Array to Dictionary", { 1 })
            Create("Invalid table key type used", { [true] = 1 })
            Create("Invalid table key type used", { Other = { [true] = 1 }, AgentRadius = "x" })
            local Cyclic = {}
            Cyclic.a = Cyclic
            Create("tables cannot be cyclic", { Other = Cyclic })
            local Deep = {}
            for _ = 1, 150 do Deep = { a = Deep } end
            Create("Max lua stack size reached", Deep)
            Create("Unable to cast string to float", { AgentRadius = "x" })
            Create("Unable to cast Array to float", { AgentHeight = {} })
            Create("Unable to cast Dictionary to float", { WaypointSpacing = { W = 1 } })
            Create("Unable to cast null to float", { AgentRadius = coroutine.running() })
            Create("Unable to cast string to bool", { AgentCanJump = "1" })
            Create("Unable to cast Function to bool", { AgentCanClimb = print })
            Create("Unable to cast Array to Dictionary", { Costs = { 1 } })
            Create("Unable to cast bool to Dictionary", { PathSettings = true })
            Create("Unable to cast string to bool", { PathSettings = { SupportPartialPath = "x" } })
            Create("The cost for A should be a number.", { Costs = { B = "5", A = "5", C = 1 } })
            Create("The cost for <token> (Enum.Material.Grass) should be a number.", { Costs = { [Enum.Material.Grass] = "5" } })
            -- which of two is refused: the bools, PathSettings, the radius, the height, the costs, the spacing
            Create("Unable to cast Vector3 to bool", { AgentCanJump = Vector3.one, AgentCanClimb = {} })
            Create("Unable to cast Vector3 to bool", { AgentCanClimb = Vector3.one, PathSettings = 5 })
            Create("Unable to cast double to Dictionary", { PathSettings = 5, AgentRadius = "x" })
            Create("Unable to cast Vector3 to float", { AgentRadius = Vector3.one, AgentHeight = {} })
            Create("Unable to cast Vector3 to float", { AgentHeight = Vector3.one, Costs = 5 })
            Create("The cost for W should be a number.", { Costs = { W = "x" }, WaypointSpacing = {} })
            for _, Text in { "5a", " 5", "0x10", ".5", "1e", "-inf", "nanx", "5\0" } do
                PS:CreatePath({ AgentRadius = Text })
            end
            PS:CreatePath(setmetatable({}, { __index = function() return "x" end }))
            PS:CreatePath(nil, 5)
            assert(Calls == 0)
            -- the deprecated cutoff keeps nothing
            PS.EmptyCutoff = 5
            assert(PS.EmptyCutoff == 0)
            print("done")
            "##,
            0.1,
        );
        done(&lines);
        assert_eq!(missing, Vec::<String>::new());
    }
}

/// In an empty world the calls check their arguments at once, yield, and leave NoPath with no waypoints and no change
/// signal; each member reports itself once, however often it is called.
#[test]
fn an_unsupported_computation_ends_in_no_path_and_reports_itself() {
    for options in [play(), server()] {
        let (lines, missing) = run(
            options,
            r##"
            local PS = game:GetService("PathfindingService")
            local o, f = Vector3.zero, Vector3.new(20, 0, 0)
            local p = PS:CreatePath()
            local function Fails(Want, F, ...)
                local Ok, Why = pcall(F, ...)
                assert(not Ok and Why == Want, `{Ok} {Why} (wanted {Want})`)
            end
            for _, F in { function(...) p:ComputeAsync(...) end, function(...) PS:FindPathAsync(...) end } do
                Fails("Argument 2 missing or nil", F)
                Fails("Argument 2 missing or nil", F, "x")
                Fails("Argument 1 missing or nil", F, nil, f)
                Fails("Unable to cast Array to Vector3", F, "x", {})
                Fails("Unable to cast CoordinateFrame to Vector3", F, CFrame.identity, f)
                Fails("Unable to cast Rect2D to Vector3", F, Rect.new(0, 0, 0, 0), f)
                Fails("Unable to cast string to Vector3", F, "5000, 0", f)
                Fails("PathfindingService: path request is too long.", F, "5000; 0; 0", o)
                Fails("PathfindingService: path request is too long.", F, o, Vector3.new(2000, 2000, 1000.5))
            end
            Fails("Argument 3 missing or nil", PS.ComputeRawPathAsync, PS, "x", {})
            Fails("Unable to cast string to float", PS.ComputeSmoothPathAsync, PS, "x", {}, "x")
            Fails("PathfindingService: path request is too long.", PS.ComputeRawPathAsync, PS, o, Vector3.new(0, 3000.5, 0), "5a")
            local Line
            table.sort({ 2, 1 }, function(A, B)
                if not Line then
                    Line = select(2, pcall(p.ComputeAsync, p, o, f))
                    Fails("PathfindingService: path request is too long.", p.ComputeAsync, p, o, Vector3.new(0, -math.huge, 0))
                end
                return A < B
            end)
            assert(Line == "thread is not yieldable", Line)

            local Changes = 0
            p.Changed:Connect(function() Changes += 1 end)
            for _ = 1, 3 do
                assert(select("#", p:ComputeAsync(o, Vector3.new(2000, 2000, 1000))) == 0)
                assert(p.Status == Enum.PathStatus.NoPath and #p:GetWaypoints() == 0 and p:CheckOcclusionAsync(1) == -1)
            end
            p:ComputeAsync(Vector3.new(0 / 0, 0, 0), f)
            for _, Member in { "FindPathAsync", "ComputeRawPathAsync", "ComputeSmoothPathAsync" } do
                local Found = PS[Member](PS, o, f, 100)
                assert(Found.ClassName == "Path" and Found ~= p and Found.Status == Enum.PathStatus.NoPath and #Found:GetWaypoints() == 0)
            end
            -- destroyed before and while it computes, and cancelled
            local Gone = PS:CreatePath()
            Gone:Destroy()
            Gone:ComputeAsync(o, f)
            task.defer(p.Destroy, p)
            p:ComputeAsync(o, f)
            local Cancelled = task.spawn(function()
                p:ComputeAsync(o, f)
                error("a cancelled thread ran")
            end)
            task.cancel(Cancelled)
            task.wait(0.3)
            assert(coroutine.status(Cancelled) == "dead" and Changes <= 1)
            print("done")
            "##,
            3.0,
        );
        done(&lines);
        assert_eq!(
            lines[..lines.len() - 1],
            [
                "missing: Path.ComputeAsync is not emulated",
                "missing: PathfindingService.FindPathAsync is not emulated",
                "missing: PathfindingService.ComputeRawPathAsync is not emulated",
                "missing: PathfindingService.ComputeSmoothPathAsync is not emulated",
            ]
        );
        assert_eq!(
            missing,
            ["Path.ComputeAsync 7", "PathfindingService.FindPathAsync 1", "PathfindingService.ComputeRawPathAsync 1", "PathfindingService.ComputeSmoothPathAsync 1"]
        );
    }
}

/// A computation answers at a step of a 10 Hz job: 6 frames a call in a row, 2 to 7 frames for a call made at Heartbeat and 1 to 6 for
/// one made at wait()'s resumptions; a step answers its calls in the order they were made, before the frame's wait() resumptions.
#[test]
fn computations_answer_at_the_steps_of_a_ten_hertz_job() {
    for options in [play(), server()] {
        let (lines, _) = run(
            options,
            r##"
            local RunService = game:GetService("RunService")
            local PS = game:GetService("PathfindingService")
            local o, f = Vector3.zero, Vector3.new(20, 0, 0)
            local p = PS:CreatePath()
            local Frame = 0
            RunService.PreAnimation:Connect(function() Frame += 1 end)
            local function Took()
                local From = Frame
                p:ComputeAsync(o, f)
                return Frame - From
            end
            -- (PreAnimation follows a frame's start: a call made at one counts its own frame)
            p:ComputeAsync(o, f)
            for _ = 1, 4 do
                local Frames = Took()
                assert(Frames == 6, Frames)
            end
            local function Range(Wait)
                local Least, Most = math.huge, 0
                for Index = 1, 12 do
                    for _ = 1, Index % 7 do task.wait() end
                    Wait()
                    local Frames = Took()
                    Least, Most = math.min(Least, Frames), math.max(Most, Frames)
                end
                return `{Least} {Most}`
            end
            -- (a call made after PreAnimation does not count its own frame: 2 to 7 frames on are 1 to 6 of these)
            local Beat, Wait = Range(function() RunService.Heartbeat:Wait() end), Range(wait)
            assert(Beat == "1 6", Beat)
            assert(Wait == "1 6", Wait)

            -- (a wait() thread resumes every other frame: of three rounds started a frame apart, some answer in one of its frames)
            local Order = {}
            local Beats
            local Alive = true
            local WithWait = 0
            task.spawn(function() while Alive do wait() table.insert(Order, "wait") end end)
            RunService.PreAnimation:Connect(function() table.insert(Order, "|") end)
            RunService.Heartbeat:Connect(function() Beats = time() end)
            for Round = 1, 3 do
                for _ = 1, Round do RunService.Heartbeat:Wait() end
                table.clear(Order)
                for _, Name in { "a", "b", "c" } do
                    task.spawn(function()
                        if Name == "b" then PS:FindPathAsync(o, f) else p:ComputeAsync(o, f) end
                        assert(time() == Beats, "time() is the last frame's")
                        table.insert(Order, Name)
                        task.defer(table.insert, Order, "deferred " .. Name)
                    end)
                end
                task.wait(0.3)
                local Text = table.concat(Order, " ")
                local Frame = string.match(Text, "| ([^|]*a b c[^|]*)|")
                assert(Frame == "a b c deferred a deferred b deferred c " or Frame == "a b c wait deferred a deferred b deferred c ", Text)
                if string.find(Frame, "wait") then WithWait += 1 end
            end
            Alive = false
            assert(WithWait > 0)
            print("done")
            "##,
            14.0,
        );
        done(&lines);
    }
}

/// Edit mode's scripts (a plugin's) get the same answers, and the call resumes there too.
#[test]
fn an_edit_run_answers_too() {
    let (lines, missing) = run(
        Options::default(),
        r##"
        local p = game:GetService("PathfindingService"):CreatePath()
        p:ComputeAsync(Vector3.zero, Vector3.one)
        assert(p.Status == Enum.PathStatus.NoPath and #p:GetWaypoints() == 0)
        print("done")
        "##,
        0.5,
    );
    done(&lines);
    assert_eq!(missing, ["Path.ComputeAsync 1"]);
}

const SCENE: &str = r##"
local service = game:GetService("PathfindingService")
local v = Vector3.new
local function block(position, size)
    local part = Instance.new("Part")
    part.Size = size
    part.Anchored = true
    part.Position = position
    part.Parent = workspace
    return part
end
local a, b = v(0, 2, 0), v(20, 2, 0)
local success, noPath = Enum.PathStatus.Success, Enum.PathStatus.NoPath
"##;

fn walk(source: &str) {
    for options in [play(), server()] {
        let (lines, missing) = run(options, &format!("{SCENE}\n{source}\nprint('done')"), 6.0);
        done(&lines);
        assert!(missing.is_empty(), "{missing:?}");
    }
}

#[test]
fn a_terrain_ceiling_only_blocks_the_curb_beneath_it() {
    walk(r##"
        block(v(0, 1.5, 0), v(200, 2, 100))
        workspace.Terrain:FillBlock(CFrame.new(0, 16, 0), v(72, 16, 120), Enum.Material.Brick)
        task.wait()
        local path = service:CreatePath({AgentCanJump=false, AgentHeight=5})
        local from, to = v(-70, 5.5, 0), v(70, 5.5, 0)
        path:ComputeAsync(from, to)
        assert(path.Status == success)
        local curb = block(v(90, 3, 40), v(4, 1, 4))
        assert(path:CheckOcclusionAsync(1) == -1, "distant curb")
        path:ComputeAsync(from, to)
        assert(path.Status == success and #path:GetWaypoints() == 36)
        curb.Position = v(0, 3, 0)
        assert(path:CheckOcclusionAsync(1) > 0, "low ceiling over local curb")
        path:ComputeAsync(from, to)
        assert(path.Status == success)
        local widest = 0
        for _, pt in path:GetWaypoints() do widest = math.max(widest, math.abs(pt.Position.Z)) end
        assert(widest >= 2 and widest < 10, tostring(widest))
    "##);
}

#[test]
fn a_terrain_interior_cannot_be_opened_by_partial_occupancy() {
    walk(r##"
        block(v(0, -1, 0), v(100, 2, 100))
        local t = workspace.Terrain
        local path = service:CreatePath({AgentCanJump=false})
        local from, to = v(-16, 3, 0), v(16, 3, 0)
        for _, material in {Enum.Material.Brick, Enum.Material.Rock} do
            t:FillRegion(Region3.new(v(-32, -12, -12), v(32, 12, 12)), 4, material)
            task.wait()
            path:ComputeAsync(from, to)
            assert(path.Status == noPath)
            for _, x in {-16, 16} do
                local at = v(x, 0, 0)
                t:WriteVoxels(Region3.new(at, at + v(4, 4, 4)), 4, {{{material}}}, {{{255/256}}})
            end
            task.wait()
            path:ComputeAsync(from, to)
            assert(path.Status == noPath and #path:GetWaypoints() == 0, "buried endpoints")
            t:Clear()
            task.wait()
            path:ComputeAsync(from, to)
            assert(path.Status == success)
        end
    "##);
}

#[test]
fn terrain_away_from_a_route_or_below_a_bridge_does_not_disable_it() {
    walk(r##"
        local t=workspace.Terrain
        block(v(0,-1,0),v(200,2,200))
        t:FillBlock(CFrame.new(800,5,20),v(32,32,32),Enum.Material.Grass)
        t:FillBlock(CFrame.new(0,-12,0),v(64,16,64),Enum.Material.Water)
        task.wait()
        local path=service:CreatePath({AgentCanJump=false})
        path:ComputeAsync(a,b)
        assert(path.Status==success and #path:GetWaypoints()==6)
        for _,point in path:GetWaypoints() do assert(point.Label=="Plastic" and point.Position.Y==0) end
        assert(path:CheckOcclusionAsync(1)==-1)
    "##);
}

#[test]
fn paths_cross_published_terrain_and_observe_cell_edits() {
    walk(r##"
        local t=workspace.Terrain
        t:FillBlock(CFrame.new(0,-8,0),v(160,16,96),Enum.Material.Brick)
        task.wait()
        local left,right=v(-20,3,0),v(20,3,0)
        local path=service:CreatePath({AgentCanJump=false})
        local blocked,unblocked={},{}
        path.Blocked:Connect(function(i) table.insert(blocked,i) end)
        path.Unblocked:Connect(function(i) table.insert(unblocked,i) end)
        path:ComputeAsync(left,right)
        assert(path.Status==success and #path:GetWaypoints()==11)
        for _,point in path:GetWaypoints() do
            assert(point.Label=="Brick" and point.Position.Y==0)
        end
        local function wall(material)
            t:FillBlock(CFrame.new(0,12,0),v(8,24,16),material)
            task.wait(.25)
        end
        wall(Enum.Material.Brick)
        local at=path:CheckOcclusionAsync(1)
        assert(at>1 and at<11 and #blocked==1 and blocked[1]==at, tostring(at))
        local detour=service:FindPathAsync(left,right)
        assert(detour.Status==success)
        local widest=0
        for _,point in detour:GetWaypoints() do widest=math.max(widest,math.abs(point.Position.Z)) end
        assert(widest>=9.99)
        wall(Enum.Material.Air)
        assert(path:CheckOcclusionAsync(1)==-1 and #unblocked==1)
        t:Clear()
        task.wait(.25)
        assert(path:CheckOcclusionAsync(1)>0)
    "##);
}

#[test]
fn grass_and_a_part_share_navigation_and_use_the_correct_material() {
    walk(r##"
        local t=workspace.Terrain
        t:FillBlock(CFrame.new(0,-8,0),v(128,16,80),Enum.Material.Grass)
        local endBlock=block(v(82,1,0),v(60,2,50))
        task.wait()
        local p=service:CreatePath({AgentCanJump=false})
        p:ComputeAsync(v(-12,5,0),v(88,5,0))
        assert(p.Status==success)
        local pts=p:GetWaypoints()
        assert(pts[1].Label=="Grass" and pts[#pts].Label=="Plastic")
        for _,pt in pts do assert(math.abs(pt.Position.Y-2)<.01 and math.abs(pt.Position.Z)<.01) end
        local wall=block(v(4,10,0),v(4,16,20))
        assert(p:CheckOcclusionAsync(1)>0)
        wall:Destroy()
        assert(p:CheckOcclusionAsync(1)==-1)
    "##);
}

#[test]
fn terrain_walls_are_obstacles_on_a_part_floor() {
    walk(r##"
        block(v(0,-1,0),v(150,2,80))
        local t=workspace.Terrain
        t:FillBlock(CFrame.new(0,8,0),v(8,48,96),Enum.Material.Brick)
        task.wait()
        local p=service:CreatePath({AgentCanJump=false})
        p:ComputeAsync(v(-20,3,0),v(20,3,0))
        assert(p.Status==noPath)
        p:ComputeAsync(v(0,3,-12),v(0,3,12))
        assert(p.Status==noPath)
        t:Clear()
        task.wait()
        p:ComputeAsync(v(-20,3,0),v(20,3,0))
        assert(p.Status==success)
    "##);
}

#[test]
fn grounded_points_follow_the_floor_and_keep_their_types() {
    walk(r##"
        local floor = block(v(0, -1, 0), v(200, 2, 200))
        local path = service:FindPathAsync(a, b)
        local points, coordinates = path:GetWaypoints(), path:GetPointCoordinates()
        assert(path.Status == success and #points == 6 and #coordinates == 6)
        for i, point in points do
            assert(typeof(point) == "PathWaypoint" and point.Action == Enum.PathWaypointAction.Walk)
            assert(point.Label == "Plastic" and point.Position == v((i-1)*4, 0, 0))
            assert(coordinates[i] == point.Position)
        end
        assert(not pcall(function() points[1].Label = "changed" end))
        points[1], coordinates[2] = nil, nil
        assert(path:GetWaypoints()[1].Position == Vector3.zero and path:GetPointCoordinates()[2] == v(4, 0, 0))
        local changes = 0
        path.Changed:Connect(function() changes += 1 end)
        path:GetPropertyChangedSignal("Status"):Connect(function() changes += 1 end)
        path:ComputeAsync(a, a)
        assert(path.Status == noPath and #path:GetWaypoints() == 0)
        floor.Material = Enum.Material.Concrete
        path:ComputeAsync(a, v(19, 2, 0))
        local again = path:GetWaypoints()
        assert(#again == 6 and again[5].Position.X == 16 and again[6].Position.X == 19 and again[3].Label == "Concrete")
        local ends = service:CreatePath({WaypointSpacing = math.huge})
        ends:ComputeAsync(a, v(19, 2, 0))
        assert(#ends:GetWaypoints() == 2 and changes == 0)
    "##);
}

#[test]
fn rerouting_checks_the_whole_segment_and_the_live_world() {
    walk(r##"
        block(v(0, -1, 0), v(200, 2, 200))
        local p = service:CreatePath({AgentCanJump = false})
        local blocked, unblocked = {}, {}
        p.Blocked:Connect(function(index) table.insert(blocked, index) end)
        p.Unblocked:Connect(function(index) table.insert(unblocked, index) end)
        p:ComputeAsync(a, b)
        assert(p:CheckOcclusionAsync(1) == -1)
        for _, i in {0, 7} do
            local ok, err = pcall(p.CheckOcclusionAsync, p, i)
            assert(not ok and err == "Start point value is invalid", err)
        end
        local wall = block(v(10, 9, 0), v(3, 18, 18))
        assert(p:CheckOcclusionAsync(1) == 3 and p:CheckOcclusionAsync("2") == 3 and p:CheckOcclusionAsync(3) == -1)
        assert(#blocked == 1 and blocked[1] == 3 and #unblocked == 0)
        wall.CanCollide = false
        assert(p:CheckOcclusionAsync(1) == -1)
        task.wait(0.2)
        assert(#unblocked == 1 and unblocked[1] == 4)
        wall.CanCollide = true
        p:ComputeAsync(a, b)
        assert(p.Status == success and p:CheckOcclusionAsync(1) == -1)
        local detour, points = 0, p:GetPointCoordinates()
        for i, point in points do
            detour = math.max(detour, math.abs(point.Z))
            if i > 1 then
                assert((points[i-1] - point).Magnitude <= 4.001)
                for j = 0, 50 do
                    local sample = points[i-1]:Lerp(point, j / 50)
                    assert(math.abs(sample.X - 10) >= 3.5 or math.abs(sample.Z) >= 11)
                end
            end
        end
        assert(detour >= 11 and points[1] == Vector3.zero and points[#points] == v(20, 0, 0))
        p:ComputeAsync(a, b)
        for i, point in p:GetPointCoordinates() do assert(point == points[i]) end
        wall:Destroy()
        p:ComputeAsync(a, b)
        assert(#p:GetWaypoints() == 6)
    "##);
}

#[test]
fn agent_size_headroom_and_disconnected_floors() {
    walk(r##"
        local floor = block(v(10, -1, 0), v(32, 2, 12))
        local south = block(v(10, 6, -4), v(1, 12, 5))
        local north = block(v(10, 6, 4), v(1, 12, 5))
        local settings = {AgentCanJump = false, AgentRadius = "1", WaypointSpacing = 2}
        local slim = service:CreatePath(settings)
        settings.AgentRadius = 2
        local wide = service:CreatePath(settings)
        local function expect(p, status, count)
            p:ComputeAsync(a, b)
            assert(p.Status == status and #p:GetWaypoints() == count, tostring(p.Status))
        end
        expect(slim, success, 11)
        expect(wide, noPath, 0)
        south:Destroy()
        north:Destroy()
        local lintel = block(v(11, 5, 0), v(0.1, 2, 20))
        expect(slim, noPath, 0)
        local short = service:CreatePath({AgentCanJump=false, AgentHeight=3, WaypointSpacing=math.huge})
        expect(short, success, 2)
        lintel:Destroy()
        floor:Destroy()
        local left = block(v(0, -1, 0), v(20, 2, 20))
        local right = block(v(20, -1, 0), v(20, 2, 20))
        expect(short, success, 2)
        right.Position += v(2, 0, 0)
        assert(short:CheckOcclusionAsync(1) == 2)
        expect(short, noPath, 0)
        assert(short:CheckOcclusionAsync(1) == -1)
        right.Position -= v(2, 0, 0)
        expect(short, success, 2)
    "##);
}

#[test]
fn humanoid_models_are_not_walls_or_support() {
    walk(r##"
        local floor = block(v(0, 319, 0), v(120, 2, 100))
        local rig = Instance.new("Model", workspace)
        local humanoid = Instance.new("Humanoid", rig)
        humanoid.RequiresNeck = false
        local function body(name, position, size)
            local p = block(position, size)
            p.Name = name
            p.Parent = rig
            return p
        end
        local root = body("HumanoidRootPart", v(0, 323, 0), v(2, 2, 1))
        body("Torso", root.Position, root.Size)
        body("Head", v(0, 324.5, 0), v(2, 1, 1))
        body("Left Leg", v(-0.5, 321, 0), v(1, 2, 1))
        body("Right Leg", v(0.5, 321, 0), v(1, 2, 1))
        local path = service:CreatePath({AgentCanJump=false, AgentRadius=2})
        local from, goal = v(-30, 323, 0), v(30, 323, 0)
        local function straight(a, b, count)
            path:ComputeAsync(a, b)
            local points = path:GetWaypoints()
            assert(path.Status == success and #points == count)
            for _, pt in points do assert(pt.Position.Y == 320 and pt.Position.Z == 0) end
            assert(path:CheckOcclusionAsync(1) == -1)
        end
        straight(root.Position, goal, 9)
        straight(goal, root.Position, 9)
        straight(from, goal, 16)
        rig:Destroy()
        rig = Instance.new("Model", workspace)
        Instance.new("Humanoid", rig)
        local wall = body("Wall", v(0, 324, 0), v(4, 8, 4))
        straight(from, goal, 16)
        wall.Parent = workspace
        wall.Name = "HumanoidRootPart"
        assert(path:CheckOcclusionAsync(1) > 0)
        path:ComputeAsync(v(0, 323, 0), goal)
        assert(path.Status == noPath and #path:GetWaypoints() == 0)
        path:ComputeAsync(from, goal)
        local detour = 0
        for _, pt in path:GetWaypoints() do detour = math.max(detour, math.abs(pt.Position.Z)) end
        assert(path.Status == success and detour >= 4)
        wall:Destroy()
        local curb = block(v(0, 320.2, 0), v(4, 0.4, 100))
        path:ComputeAsync(from, goal)
        assert(path.Status == success and #path:GetWaypoints() == 17 and path:CheckOcclusionAsync(1) == -1)
    "##);
}

#[test]
fn only_close_opposing_floor_edges_span_a_seam() {
    walk(r##"
        local path = service:CreatePath({AgentCanJump=false})
        for _, axis in {Vector3.xAxis, Vector3.zAxis} do
            local size = v(30, 2, 30) + axis * 10
            local left, right = block(v(0, 419, 0), size), block(v(0, 419, 0), size)
            local a, b = v(0, 422, 0) - 23*axis, v(0, 422, 0) + 23*axis
            local function separate(width)
                left.Position = v(0, 419, 0) - (20 + width/2)*axis
                right.Position = v(0, 419, 0) + (20 + width/2)*axis
            end
            for _, width in {0.02, 0.1, 0.5, 1, 1.5, 1.99} do
                separate(width)
                path:ComputeAsync(a, b)
                assert(path.Status == success and #path:GetWaypoints() == 13)
                assert(path:CheckOcclusionAsync(1) == -1)
            end
            separate(2)
            assert(path:CheckOcclusionAsync(1) > 0)
            for _, width in {2, 2.1, 3, 5} do
                separate(width)
                path:ComputeAsync(a, b)
                assert(path.Status == noPath and #path:GetWaypoints() == 0)
            end
            left:Destroy()
            right:Destroy()
        end
        -- Both axes are close, but there are no facing edges. A sliver of overlap
        -- too narrow for the agent is not a bridge either.
        local left = block(v(-10.5, 419, -10.5), v(20, 2, 20))
        local right = block(v(10.5, 419, 10.5), v(20, 2, 20))
        for _, shift in {0, 2} do
            right.Position -= v(0, 0, shift)
            path:ComputeAsync(left.Position + v(0,3,0), right.Position + v(0,3,0))
            assert(path.Status == noPath)
        end
    "##);
}

#[test]
fn small_curbs_raise_the_walk_and_require_headroom() {
    walk(r##"
        block(v(0, 419, 0), v(80, 2, 30))
        local a, b = v(-23, 422, 0), v(23, 422, 0)
        local path = service:CreatePath({AgentCanJump=false})
        local curb = block(v(0, 420.5, 0), v(6, 1, 30))
        curb.Material = Enum.Material.Concrete
        local function rise(height)
            curb.Size = v(6, height, 30)
            curb.Position = v(0, 420 + height/2, 0)
        end
        for _, height in {0.02, 0.1, 0.25, 0.5, 0.75, 1} do
            rise(height)
            path:ComputeAsync(a, b)
            local points = path:GetWaypoints()
            assert(path.Status == success and #points == 13 and path:CheckOcclusionAsync(1) == -1)
            local peak = 420
            for _, pt in points do
                peak = math.max(peak, pt.Position.Y)
                assert(pt.Action == Enum.PathWaypointAction.Walk and pt.Position.Z == 0)
            end
            assert(math.abs(peak - 420 - height) < 0.03)
        end
        local roof = block(v(0, 425.5, 0), v(5, 1, 30))
        assert(path:CheckOcclusionAsync(1) > 0)
        path:ComputeAsync(a, b)
        assert(path.Status == noPath)
        roof.Position += v(0, 1, 0)
        path:ComputeAsync(v(0, 422, 0), b)
        assert(path.Status == success and path:GetWaypoints()[1].Position.Y == 421)
        assert(path:CheckOcclusionAsync(1) == -1)
        roof:Destroy()
        rise(1.01)
        assert(path:CheckOcclusionAsync(1) > 0)
        for _, height in {1.01, 1.25, 1.5, 4} do
            rise(height)
            path:ComputeAsync(a, b)
            assert(path.Status == noPath and #path:GetWaypoints() == 0)
        end
    "##);
}

#[test]
fn a_needed_jump_stays_unsupported() {
    let (lines, missing) = run(server(), &format!(r##"{SCENE}
        block(v(-21, 419, 0), v(40, 2, 30))
        block(v(21, 419, 0), v(40, 2, 30))
        local path = service:CreatePath({{AgentCanJump=true}})
        path:ComputeAsync(v(-23, 422, 0), v(23, 422, 0))
        assert(path.Status == noPath and #path:GetWaypoints() == 0)
        print("done")
    "##), 1.0);
    done(&lines);
    assert_eq!(missing, ["Path.ComputeAsync 1"]);
}

#[test]
fn obsolete_computations_never_overwrite_a_route() {
    walk(r##"
        block(v(0, -1, 0), v(200, 2, 200))
        local p = service:CreatePath({AgentCanJump = false})
        p:ComputeAsync(a,b)
        assert(not pcall(p.ComputeAsync, p, a, v(5000, 2, 0)))
        assert(not pcall(p.ComputeAsync, p, nil, b))
        block(v(10, 8, 0), v(5, 16, 200))
        local thread = task.spawn(function() p:ComputeAsync(a,b) end)
        task.cancel(thread)
        task.wait(0.3)
        assert(p.Status == success and #p:GetWaypoints() == 6)
        p:ComputeAsync(a,b)
        assert(p.Status == noPath and #p:GetPointCoordinates() == 0)
    "##);
}

#[test]
fn distant_walls_and_nested_worlds_use_workspace_geometry_only() {
    walk(r##"
        local origin = v(865, 0, 335)
        local from, goal = origin + v(-20, 2, 0), origin + v(20, 2, 0)
        block(origin - Vector3.yAxis, v(100, 2, 80))
        local wall = block(origin + v(0, 10, 0), v(3, 20, 18))
        local other = Instance.new("WorldModel", workspace)
        local divider = block(origin + v(0, 10, 0), v(2, 20, 100))
        divider.Parent = other
        local sphere = block(origin + v(32, 2, 24), v(4,4,4))
        sphere.Shape = Enum.PartType.Ball
        local p = service:CreatePath({AgentCanJump=false, AgentRadius=2})
        p:ComputeAsync(from, goal)
        local detour = 0
        for _, pt in p:GetWaypoints() do detour = math.max(detour, math.abs(pt.Position.Z - origin.Z)) end
        assert(p.Status == success and detour >= 11)
        wall.CFrame *= CFrame.Angles(0, math.rad(35), 0)
        p:ComputeAsync(from, goal)
        assert(p.Status == success and p:CheckOcclusionAsync(1) == -1)
        local previous
        for _, point in p:GetPointCoordinates() do
            if previous then
                for i = 0, 20 do
                    local q = wall.CFrame:PointToObjectSpace(previous:Lerp(point, i/20))
                    assert(math.abs(q.X) >= 3.5 or math.abs(q.Z) >= 11)
                end
            end
            previous = point
        end
        wall.Parent = other
        p:ComputeAsync(from, goal)
        assert(p.Status == success and #p:GetWaypoints() == 11)
    "##);
}

#[test]
fn an_unsupported_collider_raises_in_strict_mode_without_changing_the_previous_path() {
    let options = Options { unemulated: crate::UnemulatedMode::Error, ..server() };
    let (lines, missing) = run(options, &format!(r##"{SCENE}
        block(v(0, -1, 0), v(200, 2, 200))
        local p = service:CreatePath()
        p:ComputeAsync(a, b)
        local sphere = block(v(10, 2, 0), v(4,4,4))
        sphere.Shape = Enum.PartType.Ball
        local ok, err = pcall(p.ComputeAsync, p, a, b)
        assert(not ok and string.find(err, "Path.ComputeAsync is not emulated", 1, true))
        assert(p.Status == success and #p:GetWaypoints() == 6)
        print("done")
    "##), 1.0);
    done(&lines);
    assert_eq!(missing, ["Path.ComputeAsync 1"]);
}

#[test]
fn unsupported_queries_still_report_themselves() {
    let (lines, missing) = run(server(), &format!(r##"{SCENE}
        block(v(0, -1, 0), v(200, 2, 200))
        for _, parameters in {{ {{Costs = {{Water = 10}}}}, {{AgentCanClimb = true}}, {{PathSettings = {{SupportPartialPath = true}}}},
            {{WaypointSpacing = 1e-20}}, {{AgentRadius = math.huge}}, {{AgentHeight = 0}} }} do
            local path = service:CreatePath(parameters)
            path:ComputeAsync(a,b)
            assert(path.Status == noPath and #path:GetWaypoints() == 0)
        end
        print("done")
    "##), 2.0);
    done(&lines);
    assert_eq!(missing, ["Path.ComputeAsync 6"]);
}
