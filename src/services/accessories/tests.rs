//! Script-facing checks for the Studio 0.747.0.7471481 humanoid_descriptions and humanoid_accessory_welds captures.
use crate::{Emulator, Engine, Options, RunContext, mount::ProjectSpec};

fn check(run_context: RunContext, physics: bool, source: &str) {
    let options = Options { mode: "play".into(), local_player: matches!(run_context, RunContext::Client), run_context, physics, ..Options::default() };
    let emulator = Emulator::start(Engine::new(options).unwrap(), &ProjectSpec::default()).unwrap();
    let call = emulator.run("Appearance", source).unwrap();
    emulator.run_until(0.1).unwrap();
    assert!(call.is_finished().unwrap(), "{:?}", emulator.output());
}

#[test]
fn description_colours_and_body_part_children_stay_in_sync() {
    check(RunContext::Server, false, r#"
        local description = Instance.new("HumanoidDescription")
        local head = Instance.new("BodyPartDescription")
        head.BodyPart = Enum.BodyPart.Head
        head.Color = Color3.new(0.5, 0.25, 0.75)
        head.Parent = description
        assert(description.HeadColor == head.Color, "adopt a child with a colour")
        description.HeadColor = Color3.new(1, 0, 0)
        assert(head.Color == description.HeadColor and #description:GetChildren() == 1, "update the existing child")
        description.Head = 42
        assert(head.AssetId == 42 and #description:GetChildren() == 1, "same child for asset metadata")
        head.BodyPart = Enum.BodyPart.RightArm
        assert(description.Head == 0 and description.HeadColor == Color3.new(), "old limb cleared")
        assert(description.RightArm == 42 and description.RightArmColor == head.Color, "new limb set")
        head.AssetId = 0
        head.Color = Color3.new(0, 1, 0)
        assert(description.RightArm == 0 and description.RightArmColor == head.Color, "child edits")
        local other = Instance.new("HumanoidDescription")
        head.Parent = other
        assert(description.RightArmColor == Color3.new() and other.RightArmColor == head.Color, "move")
        head:Destroy()
        assert(other.RightArmColor == Color3.new(), "remove")
    "#);
}

#[test]
fn apply_and_read_back_copy_the_six_body_part_descriptions() {
    for role in [RunContext::Client, RunContext::Server] {
        check(role, false, r#"
            local description = Instance.new("HumanoidDescription")
            local rig = game:GetService("Players"):CreateHumanoidModelFromDescriptionAsync(description, Enum.HumanoidRigType.R15)
            rig.Parent = workspace
            local h = rig.Humanoid
            local added, removed = 0, 0
            rig.DescendantAdded:Connect(function(child)
                if child:IsA("BodyPartDescription") then added += 1 end
            end)
            rig.DescendantRemoving:Connect(function(child)
                if child:IsA("BodyPartDescription") then removed += 1 end
            end)
            for i, limb in Enum.BodyPart:GetEnumItems() do
                description[limb.Name .. "Color"] = Color3.new(i / 8, 0, 0)
            end
            h:ApplyDescriptionAsync(description)
            task.wait()
            local kept = h.HumanoidDescription
            local copy = h:GetAppliedDescription()
            assert(added == 6 and removed == 0 and #copy:GetChildren() == 6, "six colour children")
            for _, child in copy:GetChildren() do
                local name = child.BodyPart.Name .. "Color"
                assert(child:IsA("BodyPartDescription") and child.Color == description[name], "part colour")
                child.Color = Color3.new(0, 1, 0)
                assert(copy[name] == child.Color and kept[name] ~= child.Color and description[name] ~= child.Color, "independent copy")
            end
            h:ApplyDescriptionAsync(Instance.new("HumanoidDescription"))
            task.wait()
            assert(removed == 6 and #h.HumanoidDescription:GetChildren() == 0, "replace with a blank description")
        "#);
    }
}

#[test]
fn height_writes_resize_a_description_rig_with_or_without_physics() {
    for role in [RunContext::Client, RunContext::Server] {
        for physics in [false, true] {
            check(role, physics, r#"
                local d = Instance.new("HumanoidDescription")
                local rig = game:GetService("Players"):CreateHumanoidModelFromDescriptionAsync(d, Enum.HumanoidRigType.R15)
                for _, child in rig:GetChildren() do
                    if child:IsA("BasePart") then child.Anchored = true end
                end
                local h, root = rig.Humanoid, rig.HumanoidRootPart
                local head = rig.Head.Size
                rig.Parent = workspace
                h.BodyHeightScale.Value = 1.1
                assert(math.abs(root.Size.Y - 2.2) < 1e-6 and math.abs(root.RootRigAttachment.Position.Y + 1.1) < 1e-6, "root and pivot")
                assert(math.abs(h.HipHeight - 2.41166544) < 1e-6, "hip height")
                assert(math.abs(rig.RightUpperLeg.Size.Y - 1.49922514) < 1e-6, "authored right leg")
                assert(rig.RightLowerLeg.Size.Y == rig.LeftLowerLeg.Size.Y, "matched legs")
                assert(rig.Head.Size == head and h:GetAppliedDescription().HeightScale == 1, "preserve head and applied description")
                h.AutomaticScalingEnabled = false
                h.BodyHeightScale.Value = 0.75
                assert(math.abs(root.Size.Y - 2.2) < 1e-6, "automatic scaling disabled")
                h.AutomaticScalingEnabled = true
                assert(root.Size.Y == 1.5, "resize from the original dimensions")
                rig.Parent = nil
                h.BodyHeightScale.Value = 1
                -- Studio 0.751 updates a previously placed rig even after it leaves Workspace.
                assert(root.Size.Y == 2, "a rig keeps its scale listeners after detaching")
                rig.Parent = workspace
                assert(root.Size.Y == 2, "reparenting does not reapply the previous height")
            "#);
        }
    }
}

#[test]
fn client_height_change_joins_a_loose_accessory_once() {
    for physics in [false, true] {
        check(RunContext::Client, physics, r#"
            local description = Instance.new("HumanoidDescription")
            description.HeadScale, description.BodyTypeScale, description.ProportionScale = 1.5, 0.5, 0.25
            local rig = game:GetService("Players"):CreateHumanoidModelFromDescriptionAsync(description, Enum.HumanoidRigType.R15)
            rig.HumanoidRootPart.Anchored = true
            rig.Parent = workspace
            local cap = Instance.new("Accessory")
            local handle = Instance.new("Part")
            handle.Name, handle.Size, handle.Parent = "Handle", Vector3.new(1, 0.5, 1.5), cap
            local anchor = Instance.new("Attachment")
            anchor.Name, anchor.Position, anchor.Parent = "HatAttachment", Vector3.new(0, -0.25, 0.125), handle
            local h = rig.Humanoid
            h:AddAccessory(cap)
            task.wait()
            assert(handle.CanCollide and not handle:FindFirstChild("OriginalSize"), "still loose on the client")
            h.BodyHeightScale.Value = 1.5
            task.wait()
            local joint = handle.AccessoryRigidConstraint
            assert(joint.Attachment0 == anchor and joint.Attachment1 == rig.Head.HatAttachment, "matching attachments")
            assert(not handle.CanCollide and handle.OriginalSize.Value == Vector3.new(1, 0.5, 1.5), "worn accessory")
            assert(math.abs(handle.Size.X - 1.44792914) < 1e-6 and math.abs(anchor.Position.Y + 0.364124984) < 1e-6, "head scale")
            local size, position = handle.Size, anchor.Position
            h.BodyHeightScale.Value = 0.75
            assert(handle.AccessoryRigidConstraint == joint and handle.Size == size and anchor.Position == position, "no double scaling")
        "#);
    }
}

#[test]
fn reading_an_empty_description_caches_it_and_returns_a_detached_copy() {
    for role in [RunContext::Client, RunContext::Server] {
        check(role, false, r#"
            local rig = Instance.new("Model")
            local h = Instance.new("Humanoid")
            h.Parent, rig.Parent = rig, workspace
            assert(not h:FindFirstChildOfClass("HumanoidDescription"))
            local copy = h:GetAppliedDescription()
            local kept = h:FindFirstChildOfClass("HumanoidDescription")
            assert(kept and copy ~= kept and copy.Parent == nil, "cached blank and detached copy")
            copy.HeadColor = Color3.new(0, 1, 0)
            assert(h:GetAppliedDescription().HeadColor == Color3.new() and kept == h.HumanoidDescription, "independent blank cache")
            h:ApplyDescriptionAsync(copy)
            assert(not kept.Parent and h.HumanoidDescription.HeadColor == copy.HeadColor, "cache replaced")
            h:ApplyDescriptionAsync(h.HumanoidDescription)
            assert(h.HumanoidDescription.BodyPartDescription.Color == copy.HeadColor, "retain a reapplied child's colour")
            h.HumanoidDescription:Destroy()
            assert(h:GetAppliedDescription().HeadColor == Color3.new() and h.HumanoidDescription ~= kept, "cleared cache")
        "#);
    }
}

// Studio 0.751.0.7511587, server Play, blank generated R15, 2026-12-16.
#[test]
fn cached_description_preserves_authored_ankle_pivots_and_pending_scale_changes() {
    for physics in [false, true] {
        check(RunContext::Server, physics, r#"
            local players = game:GetService("Players")
            local rig = players:CreateHumanoidModelFromDescriptionAsync(Instance.new("HumanoidDescription"), Enum.HumanoidRigType.R15)
            local function near(a,b) assert(math.abs(a-b) < 0.0001, tostring(a) .. " expected " .. tostring(b)) end
            for _,read in {false,true} do
                local model = rig:Clone()
                model.HumanoidRootPart.Anchored = true
                model.Parent = workspace
                task.wait()
                local h = model.Humanoid
                h.HumanoidDescription:Destroy()
                model.LeftFoot.LeftAnkleRigAttachment.OriginalPosition.Value += Vector3.yAxis * .4
                if read then h:GetAppliedDescription():Destroy() end
                h.BodyHeightScale.Value = 1.1
                near(model.RightLowerLeg.Size.Y, 1.702203)
                near(model.LeftLowerLeg.Size.Y, 1.430731)
                near(h.HipHeight, 2.869263)
                model:Destroy()
            end
            local h = rig.Humanoid
            rig.HumanoidRootPart.Anchored = true
            h.BodyHeightScale.Value = 1.1
            near(rig.RightLowerLeg.Size.Y, 1.300664)
            rig.Parent = workspace
            near(rig.RightLowerLeg.Size.Y, 1.430731)
            near(h.HipHeight, 2.411665)
            local s = h.BodyHeightScale
            s.Name = "Pending"
            s.Value = 1
            s.Name = "BodyHeightScale"
            near(rig.RightLowerLeg.Size.Y, 1.300664)
            s.Parent = nil
            s.Value = 1.1
            s.Parent = h
            near(rig.RightLowerLeg.Size.Y, 1.430731)
            rig.Parent = nil
            s.Value = 1
            near(rig.RightLowerLeg.Size.Y, 1.300664)
            rig.Parent = workspace
            near(rig.RightLowerLeg.Size.Y, 1.300664)
        "#);
    }
}

#[test]
fn non_archivable_descriptions_leave_the_current_appearance_intact() {
    for physics in [false, true] {
        check(RunContext::Server, physics, r#"
            local players = game:GetService("Players")
            local d = Instance.new("HumanoidDescription")
            local make = function() return players:CreateHumanoidModelFromDescriptionAsync(d, Enum.HumanoidRigType.R15) end
            local rig = make()
            rig.HumanoidRootPart.Anchored = true
            rig.Parent = workspace
            local h = rig.Humanoid
            local prev = h.HumanoidDescription
            local colour = rig.Head.Color
            d.HeadColor, d.HeightScale, d.Archivable = Color3.new(0,1,0), 1.12, false
            for _,call in {make,function() h:ApplyDescriptionAsync(d) end} do
                local ok,err = pcall(call)
                assert(not ok and string.find(tostring(err), "HumanoidDescription could not be cloned", 1, true), tostring(err))
            end
            assert(h.HumanoidDescription == prev and h.BodyHeightScale.Value == 1 and rig.Head.Color == colour)
            prev.Archivable = false
            assert(h:GetAppliedDescription() == nil)
            d.Archivable = true
            h:ApplyDescriptionAsync(d)
            assert(h:GetAppliedDescription().HeadColor == d.HeadColor and prev.Parent == nil)
        "#);
    }
}


#[test]
fn cached_descriptions_preserve_custom_leg_correction() {
    // Same rule as humanoid_live_r15_matches_both_leg_lengths_and_child_owned_motor_offsets. A longer left leg
    // lengthens the right leg from the hip to the sole even when the Humanoid has a cached description.
    check(RunContext::Server, false, r#"
        local rig = game:GetService("Players"):CreateHumanoidModelFromDescriptionAsync(Instance.new("HumanoidDescription"), Enum.HumanoidRigType.R15)
        local h = rig.Humanoid
        rig.Parent = workspace
        rig.LeftFoot.OriginalSize.Value += Vector3.yAxis
        h.BodyHeightScale.Value = 1.1
        assert(rig.RightLowerLeg.Size.Y > rig.LeftLowerLeg.Size.Y, "custom legs must still be levelled")
    "#);
}
