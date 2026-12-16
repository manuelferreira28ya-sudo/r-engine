//! Small Studio 0.750.0.7502041 Play checks. Inputs and callbacks belong to one DataModel at a time.
use super::{Options, run, start_with};
use crate::{RunContext, UnemulatedMode};

fn check(run_context: RunContext, source: &str) {
    let (lua, engine) = start_with(Options {
        mode: "play".into(), run_context, local_player: run_context == RunContext::Client,
        unemulated: UnemulatedMode::Error, ..Options::default()
    });
    let output = run(&lua, &engine, source);
    assert!(!output.iter().any(|line| line.starts_with("error:") || line.starts_with("missing:")), "{output:?}");
}

#[test]
fn gamepad_slots_are_independent_of_connected_hardware() {
    for side in [RunContext::Client, RunContext::Server] {
        check(side, r#"
            local U = game:GetService("UserInputService")
            local E = Enum.UserInputType
            assert(#U:GetConnectedGamepads() == 0)
            local Before = U:GetNavigationGamepads()
            assert(#Before == 8 and Before[1] == E.Gamepad1 and Before[8] == E.Gamepad8)
            table.clear(Before)
            U:SetNavigationGamepad(E.Gamepad2, false)
            U:SetNavigationGamepad("Gamepad4", 0)
            assert(not U:IsNavigationGamepad(E.Gamepad2) and not U:IsNavigationGamepad(E.Gamepad4.Value))
            local After = U:GetNavigationGamepads()
            assert(#After == 6 and After[2] == E.Gamepad3 and After[3] == E.Gamepad5)
            U:SetNavigationGamepad(E.Keyboard, true)
            assert(not U:IsNavigationGamepad(E.Keyboard))
            U:SetNavigationGamepad(E.Gamepad2.Value, "true")
            U:SetNavigationGamepad("Gamepad4", true)
            assert(#U:GetNavigationGamepads() == 8)
            assert(not pcall(U.SetNavigationGamepad, U, E.Gamepad1, "wrong"))
            assert(not pcall(U.IsNavigationGamepad, U, Enum.KeyCode.Space))
        "#);
    }
}

#[test]
fn key_labels_distinguish_a_playing_client_from_the_server() {
    for side in [RunContext::Client, RunContext::Server] {
        check(side, r#"
            local U, K = game:GetService("UserInputService"), Enum.KeyCode
            local Server = game:GetService("RunService"):IsServer()
            assert(U:GetStringForKeyCode(K.Space) == (if Server then "Space" else " "))
            assert(U:GetStringForKeyCode(K.LeftControl) == (if Server then "LeftControl" else ""))
            assert(U:GetStringForKeyCode(K.LeftControl, Enum.KeyCodeStringFormat.Abbreviated) == "LCtrl")
            assert(U:GetStringForKeyCode("Return", "Abbreviated") == "Enter")
            assert(U:GetStringForKeyCode(K.ButtonA) == "ButtonA" and U:GetStringForKeyCode(K.A.Value) == "A")
            assert(not pcall(U.GetStringForKeyCode, U, K.K, "bad format"))
        "#);
    }
}

#[test]
fn grip_vectors_read_and_write_the_same_frame() {
    for side in [RunContext::Client, RunContext::Server] {
        check(side, r#"
            local T = Instance.new("Tool")
            local function Near(A, B) assert((A - B).Magnitude < 0.00001, tostring(A) .. " vs " .. tostring(B)) end
            local Count, Extra, Changed = 0, 0, {}
            T:GetPropertyChangedSignal("Grip"):Connect(function() Count += 1 end)
            T:GetPropertyChangedSignal("GripPos"):Connect(function() Extra += 1 end)
            T.Changed:Connect(function(Key) table.insert(Changed, Key) end)
            Near(T.GripForward, -Vector3.zAxis)
            T.GripPos = Vector3.new(2, 4, 6)
            T.GripPos = T.GripPos
            task.wait()
            assert(Count == 1 and Extra == 0 and table.concat(Changed, ",") == "Grip")
            T.GripForward = Vector3.new(3, 0, 0)
            Near(T.GripRight, Vector3.zAxis)
            Near(T.GripUp, Vector3.yAxis)
            Near(T.Grip.LookVector, Vector3.xAxis)
            Near(T.Grip.Position, Vector3.new(2, 4, 6))
            for _, Key in {"GripRight", "GripUp", "GripForward"} do
                local Axis = Vector3.new(1, 2, 3)
                T.Grip = CFrame.new(5, 6, 7) * CFrame.Angles(0.1, 0.2, 0.3)
                T[Key] = Axis
                Near(T[Key], Axis.Unit)
                Near(T.GripRight:Cross(T.GripUp), -T.GripForward)
                Near(T.GripPos, Vector3.new(5, 6, 7))
            end
            T.GripRight = T.GripUp
            Near(T.GripRight, -Vector3.yAxis)
            Near(T.GripForward, Vector3.zAxis)
            T.Grip = CFrame.identity
            T.GripForward = Vector3.zero
            Near(T.GripForward, Vector3.xAxis)
            local Copy = T:Clone()
            Near(Copy.GripForward, T.GripForward)
            assert(not pcall(function() Copy.GripPos = false end))
        "#);
    }
}

#[test]
fn changing_an_equipped_tool_updates_its_existing_weld() {
    check(RunContext::Server, r#"
        local Model = Instance.new("Model")
        local Torso, Arm = Instance.new("Part", Model), Instance.new("Part", Model)
        Torso.Name, Arm.Name = "Torso", "Right Arm"
        local Joint = Instance.new("Motor6D", Torso)
        Joint.Name, Joint.Part0, Joint.Part1 = "Right Shoulder", Torso, Arm
        local H = Instance.new("Humanoid", Model)
        Model.Parent = workspace
        local T = Instance.new("Tool")
        Instance.new("Part", T).Name = "Handle"
        T.Parent = workspace
        H:EquipTool(T)
        local Weld = Arm.RightGrip
        T.GripPos = Vector3.new(-2, 3, 7)
        assert(Weld.C1.Position == T.GripPos)
        T.Grip = CFrame.new(5, 6, 9)
        assert(Weld == Arm.RightGrip and Weld.C1 == T.Grip)
        H:UnequipTools()
        T.GripUp = Vector3.xAxis
        assert(Arm:FindFirstChild("RightGrip") == nil)
    "#);
}

#[test]
fn receipt_bindings_validate_each_filter_before_installing_it() {
    check(RunContext::Server, r#"
        local M = game:GetService("MarketplaceService")
        local Kind = Enum.ReceiptType.DeveloperProduct
        local function Handler() return Enum.ReceiptDecision.NotProcessedYet end
        local function Bind(Filter) return M:BindReceiptHandler(Kind, Handler, Filter) end
        local Filter = {11, 12, 12}
        local A = Bind(Filter)
        table.clear(Filter)
        assert(A.Connected and typeof(A) == "RBXScriptConnection")
        assert(not pcall(Bind, {13, 11}) and not pcall(Bind, {"12"}) and not pcall(Bind, {10.9}))
        local B = Bind({13})
        local Catch = Bind()
        assert(not pcall(Bind, {}) and not pcall(Bind, {"invalid"}))
        assert(not pcall(M.BindReceiptHandler, M, Enum.ReceiptType.RobuxTransferSender, Handler, {11}))
        local Transfer = M:BindReceiptHandler(Enum.ReceiptType.RobuxTransferSender, Handler, {})
        A:Disconnect()
        A:Disconnect()
        local Next = Bind({12})
        assert(not A.Connected and B.Connected and Next.Connected)
        B:Disconnect()
        Next:Disconnect()
        Catch:Disconnect()
        Transfer:Disconnect()
        Bind({}):Disconnect()
        assert(not pcall(M.BindReceiptHandler, M, Kind, 0))
    "#);
    check(RunContext::Client, r#"
        local M = game:GetService("MarketplaceService")
        local Ok, Err = pcall(M.BindReceiptHandler, M, Enum.ReceiptType.DeveloperProduct, function() end)
        assert(not Ok and string.find(Err, "only be called from the server", 1, true))
    "#);
}
