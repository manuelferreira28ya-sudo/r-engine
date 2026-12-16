//! Synthetic Studio 0.750/0.751 Play scenes. Every check exercises the script API.
use crate::{Engine, Options, RunContext};

fn check(source: &str, physics: bool) {
    let engine = Engine::new(Options { mode: "play".into(), run_context: RunContext::Server, local_player: false, physics, ..Options::default() }).unwrap();
    let lua = mlua::Lua::new();
    crate::lua::start(&lua, &engine).unwrap();
    crate::world::tests::run(&lua, &engine, source);
}

#[test]
fn terrain_touches_the_surface_and_water_is_only_a_sensor() {
    check(r#"
        local t = workspace.Terrain
        local p, y = Vector3.new(0,200,-2000), Vector3.yAxis
        local b = Instance.new("Part")
        b.Anchored, b.Size = true, Vector3.one * 2
        b.Parent = workspace
        t:FillBlock(CFrame.new(p - 36*y), Vector3.new(64,72,64), Enum.Material.Grass)
        task.wait()
        for _, shape in {Enum.PartType.Block, Enum.PartType.Ball} do
            b.Shape = shape
            for _, step in {{3.001,false},{3,shape==Enum.PartType.Ball},{2.999,true},{2,true},{1.001,true},{0.999,false},{-30,false}} do
                b.Position = p + y * step[1]
                local found = b:GetTouchingParts()
                assert((table.find(found,t) ~= nil) == step[2], tostring(shape).." at "..step[1])
                assert(not table.find(workspace:GetPartsInPart(b),t))
            end
        end
        b.CanCollide = false
        b.Position = p + y*2
        assert(table.find(b:GetTouchingParts(),t))
        t:FillBlock(CFrame.new(p - 36*y), Vector3.new(64,72,64), Enum.Material.Water)
        task.wait()
        b.Position = p
        assert(not table.find(b:GetTouchingParts(),t))
        assert(not pcall(function() t:GetTouchingParts() end))
        assert(not pcall(function() workspace:GetPartsInPart(t) end))
        assert(not pcall(function() workspace:Shapecast(t,y) end))
        b:Destroy()
        t:Clear()
    "#, true);
}

#[test]
fn terrain_water_distinguishes_mass_size_collision_and_sensor_touches() {
    check(r#"
        local t = workspace.Terrain
        local p, y = Vector3.new(0,200,-2000), Vector3.yAxis
        t:FillBlock(CFrame.new(p - 36*y), Vector3.new(256,72,64), Enum.Material.Water)
        task.wait()
        local function body(x, density, size)
            local b = Instance.new("Part")
            b.Size = Vector3.one * size
            b.CustomPhysicalProperties = PhysicalProperties.new(density,0.5,0)
            b.Position = p + Vector3.new(x,-30,0)
            b.Parent = workspace
            return b
        end
        local floating = body(-40,0.7,2)
        local denser = body(-20,1.5,2)
        local neutral = body(0,1,2)
        local ghost = body(20,0.7,2)
        local large = body(40,0.7,4)
        local ball = body(60,0.7,4)
        ball.Shape = Enum.PartType.Ball
        local cylinder = body(80,0.7,4)
        cylinder.Shape = Enum.PartType.Cylinder
        ghost.CanCollide = false
        local began, ended = false, false
        floating.Touched:Connect(function(thing) if thing == t then began = true end end)
        floating.TouchEnded:Connect(function(thing) if thing == t then ended = true end end)
        task.wait(1)
        local function near(b, v, allowance)
            assert(math.abs(b.AssemblyLinearVelocity.Y - v) < allowance, b.Name .. " expected " .. v .. " got " .. b.AssemblyLinearVelocity.Y)
        end
        near(floating,10.33,0.4)
        near(denser,-17.2,1.2)
        near(large,20.3,1)
        near(ball,13.77,0.75)
        near(cylinder,16.22,0.75)
        assert(math.abs(neutral.Position.Y - p.Y + 30) < 0.6)
        assert(ghost.Position.Y < p.Y - 100)
        assert(began and not ended and not table.find(floating:GetTouchingParts(),t))
        t:Clear()
        task.wait(0.25)
        assert(ended and floating.AssemblyLinearVelocity.Y < -25)
        for _,b in {floating,denser,neutral,ghost,large,ball,cylinder} do b:Destroy() end
    "#, true);
}

#[test]
fn terrain_water_floats_at_partial_displacement_and_handles_low_gravity() {
    check(r#"
        local t = workspace.Terrain
        local p, y = Vector3.new(0,200,-2000), Vector3.yAxis
        t:FillBlock(CFrame.new(p - 36*y), Vector3.new(256,72,64), Enum.Material.Water)
        task.wait()
        local g = workspace.Gravity
        workspace.Gravity = 80
        local b = Instance.new("Part")
        b.Size = Vector3.one * 2
        b.CustomPhysicalProperties = PhysicalProperties.new(0.7,0.5,0)
        b.Position = p - 30*y
        b.Parent = workspace
        b.AssemblyLinearVelocity = Vector3.new(12,0,0)
        task.wait(1)
        local v = b.AssemblyLinearVelocity
        assert(math.abs(v.Y - 4.21) < 0.3 and math.abs(v.X) < .3,tostring(v))
        workspace.Gravity = g
        b.Position = p - y*1.25
        b.AssemblyLinearVelocity = Vector3.zero
        task.wait(2.5)
        assert(math.abs(b.Position.Y - p.Y + .4) < .12 and math.abs(b.AssemblyLinearVelocity.Y) < .2, tostring(b.Position))
        b:Destroy()
        t:Clear()
    "#, true);
}

#[test]
fn coplanar_terrain_has_no_internal_walls() {
    check(r#"
        local t = workspace.Terrain
        local p = Vector3.new(0,100,-1024)
        local size = Vector3.new(256,16,256)
        local y = Vector3.yAxis
        local filter = RaycastParams.new()
        filter.FilterType = Enum.RaycastFilterType.Include
        filter.FilterDescendantsInstances = {t}
        t:FillBlock(CFrame.new(p - 8*y),size,Enum.Material.Grass)
        task.wait()
        local shape = Instance.new("Part")
        shape.Size = Vector3.one * 4
        for _,x in {-32,-5,-2,0,2,5,32} do
            local start = p + Vector3.new(x,3,17)
            local direction = Vector3.new(50,-1,0)
            local s = workspace:Spherecast(start,2,direction,filter)
            local b = workspace:Blockcast(CFrame.new(start),shape.Size,direction,filter)
            shape.CFrame = CFrame.new(start)
            local c = workspace:Shapecast(shape,direction,filter)
            assert(not s and not b and not c, "interior seam at " .. x)
        end
        local high = p + Vector3.new(-5,5,17)
        local across = Vector3.new(50,-2,0)
        local hit = workspace:Spherecast(high,2,across,filter)
        assert(hit and math.abs(hit.Distance - across.Magnitude * 0.5) < 0.01)
        t:FillBlock(CFrame.new(p + Vector3.new(28,16,16)),Vector3.new(8,32,8),Enum.Material.Brick)
        task.wait()
        local from = p + Vector3.new(-5,3,17)
        local dir = Vector3.new(50,-1,0)
        local function check(h)
            assert(h and h.Material == Enum.Material.Brick and math.abs(h.Distance - 27.0054) < 0.04, "missed wall")
        end
        check(workspace:Spherecast(from,2,dir,filter))
        check(workspace:Blockcast(CFrame.new(from),shape.Size,dir,filter))
        shape:Destroy()
        t:Clear()
    "#, true);
}

#[test]
fn spherical_tangency_includes_the_previous_chunk() {
    check(r#"
        local t = workspace.Terrain
        local b = Instance.new("Part")
        b.Shape, b.Size, b.Anchored, b.Parent = Enum.PartType.Ball, Vector3.one * 2, true, workspace
        for _,h in {60,64,68,124,128,132} do
            t:Clear()
            t:FillBlock(CFrame.new(0,h - 8,0),Vector3.new(100,16,100),Enum.Material.Grass)
            task.wait()
            b.Position = Vector3.new(0,h + 3,0)
            assert(table.find(b:GetTouchingParts(),t), "sphere at "..h)
        end
        b:Destroy()
        t:Clear()
    "#, true);
}

#[test]
fn terrain_edits_preserve_platforms_welded_to_the_terrain() {
    check(r#"
        local t = workspace.Terrain
        local function column(x)
            local p = Instance.new("Part")
            p.Size = Vector3.new(20,2,20)
            p.Position = Vector3.new(x,130,0)
            p.Parent = workspace
            local weld = Instance.new("WeldConstraint")
            weld.Part0, weld.Part1, weld.Parent = t,p,p
            local b = Instance.new("Part")
            b.Size = Vector3.one * 2
            b.Position = Vector3.new(x,137,0)
            b.Parent = workspace
            return p,b
        end
        local first,b = column(-16)
        task.wait(0.75)
        local function resting(box)
            assert(math.abs(box.Position.Y - 132) < 0.15, tostring(box.Position))
        end
        resting(b)
        t:FillBlock(CFrame.new(502,92,2),Vector3.one*4,Enum.Material.Water)
        task.wait(.75)
        resting(b)
        local second,c = column(16)
        t:FillBlock(CFrame.new(502,98,2),Vector3.one*4,Enum.Material.Grass)
        task.wait(.75)
        resting(b)
        resting(c)
        t:Clear()
        task.wait(.5)
        resting(b)
        resting(c)
        for _,part in {first,second,b,c} do part:Destroy() end
    "#, true);
}

#[test]
fn distant_terrain_edits_leave_sleeping_contacts_alone() {
    check(r#"
        local t = workspace.Terrain
        t:FillBlock(CFrame.new(0,92,0),Vector3.new(100,16,100),Enum.Material.Grass)
        local parts = {}
        local began,ended = 0,0
        for i=-2,2 do
            local b = Instance.new("Part")
            b.Size, b.Position = Vector3.one*2, Vector3.new(6*i,110,0)
            b.Touched:Connect(function(h) if h==t then began += 1 end end)
            b.TouchEnded:Connect(function(h) if h==t then ended += 1 end end)
            b.Parent = workspace
            table.insert(parts,b)
        end
        task.wait(1.7)
        local awake,starts,ends = workspace:GetNumAwakeParts(), began, ended
        assert(awake==0 and starts>=5, "resting control")
        for _,material in {Enum.Material.Water, Enum.Material.Grass, Enum.Material.Water, Enum.Material.Air} do
            t:FillBlock(CFrame.new(502,94,2),Vector3.one*4,material)
            task.wait()
            assert(workspace:GetNumAwakeParts()==awake, material.Name.." woke the boxes")
            assert(began==starts and ended==ends, "unrelated edit broke contact")
        end
        t:Clear()
        task.wait(.5)
        for _,b in parts do
            assert(b.Position.Y < 94)
            b:Destroy()
        end
    "#, true);
}

#[test]
fn flooding_a_sleeping_body_wakes_it_and_produces_a_water_touch() {
    check(r#"
        local t = workspace.Terrain
        local floor = Instance.new("Part")
        floor.Anchored, floor.Size = true, Vector3.new(48,4,48)
        floor.Position, floor.Parent = Vector3.new(0,100,0), workspace
        local box = Instance.new("Part")
        box.Size, box.Position = Vector3.one * 2, Vector3.new(0,106,0)
        box.Parent = workspace
        local wet = false
        box.Touched:Connect(function(h) if h == t then wet = true end end)
        task.wait(1.75)
        assert(workspace:GetNumAwakeParts() == 0, "box did not settle on the floor")
        t:FillBlock(CFrame.new(0,120,0),Vector3.new(100,64,100),Enum.Material.Water)
        task.wait(1)
        assert(wet and box.Position.Y > 109, "sleeping box stayed dry " .. box.Position.Y)
        box:Destroy()
        floor:Destroy()
        t:Clear()
    "#, true);
}

#[test]
fn water_drag_cannot_amplify_a_massless_float_slow_spin() {
    check(r#"
        local t = workspace.Terrain
        t:FillBlock(CFrame.new(0,120,0),Vector3.new(200,128,100),Enum.Material.Water)
        task.wait()
        workspace.Gravity = 0
        local parts = {}
        local function box(x)
            local p = Instance.new("Part")
            p.Size = Vector3.one * 2
            p.Position = Vector3.new(x,120,0)
            p.RootPriority = if x == 0 then 10 else 0
            p.Massless = x ~= 0
            p.Parent = workspace
            table.insert(parts,p)
            return p
        end
        local center = box(0)
        for _,x in {-6,6} do
            local b = box(x)
            local w = Instance.new("WeldConstraint")
            w.Part0, w.Part1, w.Parent = center,b,b
        end
        center.AssemblyAngularVelocity = Vector3.zAxis * .1
        for i=1,20 do
            task.wait()
            local speed = center.AssemblyAngularVelocity.Magnitude
            assert(speed <= .1001, "water accelerated spin to " .. tostring(speed))
        end
        assert(center.AssemblyAngularVelocity.Magnitude < .05)
        for _,b in parts do b:Destroy() end
        t:Clear()
    "#, true);
}

#[test]
fn a_surface_edit_does_not_hide_a_global_filter_change() {
    check(r#"
        local t = workspace.Terrain
        local groups = game:GetService("PhysicsService")
        groups:RegisterCollisionGroup("WaterTestGround")
        groups:CollisionGroupSetCollidable("WaterTestGround", "Default", false)
        t:FillBlock(CFrame.new(0,92,0), Vector3.new(100,16,100),Enum.Material.Grass)
        local b = Instance.new("Part")
        b.Size = Vector3.one * 2
        b.Position = Vector3.new(0,110,0)
        b.Parent = workspace
        task.wait(1.7)
        assert(math.abs(b.Position.Y - 103) < .15 and workspace:GetNumAwakeParts() == 0)
        t.CollisionGroup = "WaterTestGround"
        t:FillBlock(CFrame.new(502,94,2),Vector3.one*4,Enum.Material.Ice)
        task.wait(.75)
        assert(b.Position.Y < 84,"distant edit masked a simultaneous collision group change")
        b:Destroy()
        t.CollisionGroup = "Default"
        groups:UnregisterCollisionGroup("WaterTestGround")
        t:Clear()
    "#, true);
}

#[test]
fn continuous_immersion_and_a_solid_contact_count_as_one_touch() {
    check(r#"
        local t = workspace.Terrain
        t:FillBlock(CFrame.new(0,120,0), Vector3.new(200,88,100), Enum.Material.Water)
        t:FillBlock(CFrame.new(0,70,0), Vector3.new(200,12,100), Enum.Material.Sand)
        task.wait()
        local function observe(z)
            local p = Instance.new("Part")
            p.Size = Vector3.one * 2
            p.Position = Vector3.new(10,100,z)
            p.CustomPhysicalProperties = PhysicalProperties.new(2,.5,0)
            local began,ended = 0,0
            p.Touched:Connect(function(h) if h == t then began += 1 end end)
            p.TouchEnded:Connect(function(h) if h == t then ended += 1 end end)
            p.Parent = workspace
            return function(ends)
                if ends == 0 then assert(math.abs(p.Position.Y - 79) < .1) end
                assert(began == 1 and ended == ends, "z="..z.." began="..began.." ended="..ended)
                if ends == 1 then p:Destroy() end
            end
        end
        local seam, centre = observe(0), observe(17)
        task.wait(2.7)
        seam(0)
        centre(0)
        t:Clear()
        task.wait(.25)
        seam(1)
        centre(1)
    "#, true);
}

#[test]
fn terrain_is_published_at_simulation_and_used_by_every_cast() {
    check(r#"
        local t = workspace.Terrain
        local p, y = Vector3.new(128, 100, -128), Vector3.yAxis
        local top = p + y * 16
        local d = -y * 64
        local function ray() return workspace:Raycast(top, d) end
        t:FillBlock(CFrame.new(p - 8*y), Vector3.new(64, 16, 64), Enum.Material.Grass)
        assert(t:CountCells() > 0 and not ray(), "filled cells precede the surface")
        task.wait()
        local function check(r, distance)
            assert(r and r.Instance == t and r.Material == Enum.Material.Grass, "cast must hit grass")
            assert(math.abs(r.Distance - distance) < 0.001 and math.abs(r.Position.Y - p.Y - 2) < 0.001, "surface and distance")
            assert((r.Normal - y).Magnitude < 0.0001, "top normal")
        end
        check(ray(), 14)
        check(workspace:Spherecast(top, 2, d), 12)
        check(workspace:Blockcast(CFrame.new(top), Vector3.one * 4, d), 12)
        local probe = Instance.new("Part")
        probe.Size = Vector3.one * 4
        probe.Position = top
        check(workspace:Shapecast(probe, d), 12)
        probe.Shape = Enum.PartType.Ball
        check(workspace:Shapecast(probe, d), 12)
        assert(not workspace:Raycast(p - y*8, -d), "inside does not hit the back")
        assert(not workspace:Spherecast(p + y*4, 2, d), "initial contact is not a sweep hit")
        assert(#workspace:GetPartBoundsInBox(CFrame.new(p), Vector3.one * 16) == 0, "Terrain is not a bounds result")
        probe:Destroy()
        t:Clear()
        check(ray(), 14)
        task.wait()
        assert(not ray(), "Clear retires the old patch")
    "#, false);
}

#[test]
fn terrain_water_filters_legacy_hits_and_nearer_parts() {
    check(r#"
        local t = workspace.Terrain
        local p, y = Vector3.new(-64, 100, -64), Vector3.yAxis
        local o, d = p + y*16, -y*64
        t:FillBlock(CFrame.new(p - y*12), Vector3.new(64, 8, 64), Enum.Material.Sand)
        t:FillBlock(CFrame.new(p), Vector3.new(64, 16, 64), Enum.Material.Water)
        task.wait()
        local q = RaycastParams.new()
        local function down() return workspace:Raycast(o, d, q) end
        local function check(r, m, distance)
            assert(r and r.Instance == t and r.Material == m and math.abs(r.Distance - distance) < 0.001, "right material and distance")
        end
        check(down(), Enum.Material.Water, 8)
        check(workspace:Spherecast(o, 2, d, q), Enum.Material.Water, 6)
        check(workspace:Raycast(p - 4*y, d), Enum.Material.Sand, 2)
        q.IgnoreWater = true
        check(down(), Enum.Material.Sand, 22)
        check(workspace:Spherecast(o, 2, d, q), Enum.Material.Sand, 20)
        local ray = Ray.new(o, d)
        local inst, hit, normal, mat = workspace:FindPartOnRayWithWhitelist(ray, {t}, true)
        assert(inst == t and hit == p - y*6 and normal == y and mat == Enum.Material.Sand, "whitelist ignores water")
        inst, hit, normal, mat = workspace:FindPartOnRay(ray)
        assert(inst == t and hit == p + y*8 and normal == y and mat == Enum.Material.Water, "legacy ray returns water")
        assert(not workspace:FindPartOnRayWithIgnoreList(ray, {t}))
        q.IgnoreWater = false
        q.FilterDescendantsInstances = {t}
        assert(not down(), "Exclude")
        q.FilterType = Enum.RaycastFilterType.Include
        check(down(), Enum.Material.Water, 8)
        local closer = Instance.new("Part")
        closer.Anchored, closer.Position, closer.Parent = true, p + 12*y, workspace
        check(down(), Enum.Material.Water, 8)
        q.FilterDescendantsInstances = {workspace}
        assert(down().Instance == closer, "nearest part wins")
        closer.Position = p - 10*y
        check(down(), Enum.Material.Water, 8)
        local world = Instance.new("WorldModel", workspace)
        assert(not world:Raycast(o, d), "a WorldModel does not see Workspace terrain")
        check(workspace:Raycast(o, d), Enum.Material.Water, 8)
        world:Destroy()
        closer:Destroy()
    "#, false);
}

#[test]
fn terrain_partial_cells_use_their_occupancy_and_join_across_chunks() {
    check(r#"
        local t = workspace.Terrain
        local p, y = Vector3.new(0, 100, 64), Vector3.yAxis
        local function sample(x,z) return workspace:Raycast(p + Vector3.new(x, 32, z), -y*64) end
        t:FillBlock(CFrame.new(p + Vector3.new(2, 2, 2)), Vector3.one*4, Enum.Material.Grass)
        t:FillBlock(CFrame.new(p + Vector3.new(64,-7.5,0)), Vector3.new(64,17,64), Enum.Material.Grass)
        task.wait()
        assert(not sample(0.5,2) and math.abs(sample(2,2).Position.Y - p.Y - 10/3) < 0.001, "single-cell inset")
        for _,x in {63,64,65} do
            assert(math.abs(sample(x,0).Position.Y - p.Y - 3.015625) < 0.001, "seam at x=" .. x)
        end
        local center = p + Vector3.xAxis*64
        local region = Region3.new(center - Vector3.one*32, center + Vector3.one*32)
        t:ReplaceMaterial(region,4,Enum.Material.Grass,Enum.Material.Brick)
        task.wait()
        local r = sample(64,0)
        assert(r.Material == Enum.Material.Brick and r.Position.Y == p.Y + 4, "brick follows cell edges")
        t:FillRegion(region,4,Enum.Material.Air)
        task.wait()
        assert(not sample(64,0) and sample(2,2), "removed chunks leave unrelated surfaces in place")
    "#, false);
}

#[test]
fn terrain_supports_sleeping_parts_and_releases_them_on_clear() {
    check(r#"
        local t = workspace.Terrain
        local p, y = Vector3.new(-128, 100, 128), Vector3.yAxis
        t:FillBlock(CFrame.new(p - 8*y), Vector3.new(64,16,64), Enum.Material.Grass)
        local part = Instance.new("Part")
        part.Size = Vector3.one * 2
        part.Position = p + y*14
        local touched, ended = false, false
        part.Touched:Connect(function(other) if other == t then touched = true end end)
        part.TouchEnded:Connect(function(other) if other == t then ended = true end end)
        part.Parent = workspace
        task.wait(1.5)
        assert(math.abs(part.Position.Y - p.Y - 3) < 0.12, "grass support " .. tostring(part.Position))
        assert(touched and table.find(part:GetTouchingParts(), t), "touch sees Terrain")
        t:Clear()
        task.wait(0.4)
        assert(part.Position.Y < p.Y - 4, "sleeping part released")
        assert(ended, "terrain contact ended")
        part:Destroy()
    "#, true);
}

#[test]
fn terrain_supports_a_humanoid_and_reports_its_cell_material() {
    check(r#"
        local t = workspace.Terrain
        local p, y = Vector3.new(64, 100, -64), Vector3.yAxis
        t:FillBlock(CFrame.new(p - 8*y), Vector3.new(64,16,64), Enum.Material.Grass)
        local d = Instance.new("HumanoidDescription")
        local g = game:GetService("Players"):CreateHumanoidModelFromDescriptionAsync(d, Enum.HumanoidRigType.R6)
        g:PivotTo(CFrame.new(p + 10*y))
        g.Parent = workspace
        task.wait(1)
        local r, h = g.HumanoidRootPart, g.Humanoid
        assert(math.abs(r.Position.Y-p.Y-5) < 0.18, "rig height " .. tostring(r.Position))
        assert(h.FloorMaterial == Enum.Material.Grass, "material " .. tostring(h.FloorMaterial))
        g:Destroy()
        d:Destroy()
    "#, true);
}
