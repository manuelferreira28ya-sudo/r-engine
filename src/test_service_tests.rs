//! Public TestService playtests. Studio 0.750.0.7502041, server: object types, escaped ids, merged tags,
//! failure fields, all four case and run statuses. Timing here uses r-engine's virtual clock.

use super::{Options, run, start_with};
use crate::{RunContext, UnemulatedMode};

fn play(source: &str) -> Vec<String> {
    let (lua, engine) = start_with(Options { mode: "play".into(), unemulated: UnemulatedMode::Error, ..Options::default() });
    let output = run(&lua, &engine, source);
    assert!(!output.iter().any(|line| line.starts_with("error:") || line.starts_with("missing:")), "{output:?}");
    output
}

#[test]
fn enabled_only_in_studio_play_and_registries_are_local() {
    for (mode, studio, run_context, enabled) in [
        ("edit", true, RunContext::Client, false),
        ("play", false, RunContext::Server, false),
        ("play", false, RunContext::Client, false),
        ("play", true, RunContext::Server, true),
        ("play", true, RunContext::Client, true),
    ] {
        let options = Options { mode: mode.into(), studio, run_context, local_player: run_context == RunContext::Client, ..Options::default() };
        let (lua, engine) = start_with(options);
        let lines = run(&lua, &engine, r#"
            local S = game:GetService("TestService")
            print(S.Enabled)
            assert(not pcall(function() S.Enabled = not S.Enabled end))
            if S.Enabled then
                assert(#S:ListTests() == 0)
                S:RegisterTest("local", function(T) T:Check(true, true) end)
                assert(S:RunTestsAsync().Passed == 1)
            else
                assert(not pcall(S.RegisterTest, S, "test", function() end))
                assert(not pcall(S.RegisterSuite, S, "suite"))
                assert(not pcall(S.ListTests, S))
                assert(not pcall(S.RunTestsAsync, S))
                assert(not pcall(S.ResetTestRegistry, S))
            end
        "#);
        assert_eq!(lines[0], format!("print: {enabled}"), "{lines:?}");
        assert!(!lines.iter().any(|line| line.starts_with("missing:") || line.starts_with("error:")), "{lines:?}");
    }
}

#[test]
fn registration_inheritance_changes_and_reset() {
    play(r#"
        local S = game:GetService("TestService")
        local Changes = 0
        S.TestRegistryChanged:Connect(function() Changes += 1 end)
        local Options = { Tags = { "z", "a", "z" }, TimeoutSec = 2 }
        local Suite = S:RegisterSuite("TS/One", Options)
        Options.Tags[1], Options.TimeoutSec = "other", 3
        assert(typeof(Suite) == "Object" and tostring(Suite) == "TestSuite")
        assert(Suite:IsA("TestSuite") and Suite:IsA("Object") and not Suite:IsA("Instance"))
        assert(Suite.SuiteName == "TS/One" and Suite.TimeoutSec == 2)
        assert(Suite == S:RegisterSuite("TS/One") and Suite == S:RegisterSuite("TS/One", {}))
        assert(Suite == S:RegisterSuite("TS/One", {Tags = {"a", "z", "z"}, TimeoutSec = 2}))
        assert(not pcall(S.RegisterSuite, S, "TS/One", {Tags = {"a", "z", "z"}}))
        assert(not pcall(function() Suite.TimeoutSec = 0 end))
        local function Body() end
        local A = Suite:RegisterTest("first/x", Body, { Tags = { "z", "b" } })
        local B = Suite:RegisterTest("second", Body, { TimeoutSec = 0 })
        S:RegisterSuite("Default", { Tags = {"other"}, TimeoutSec = 2 })
        local C = S:RegisterTest("Q\\A", Body, {Tags = {"a", "a", "b"}})
        assert(A.TestId == "TS\\/One/first\\/x" and A.TimeoutSec == 2 and B.TimeoutSec == 0)
        assert(C.TestId == "Default/Q\\\\A" and C.TimeoutSec == 30)
        assert(table.concat(C:GetTestTags(), ",") == "a,b")
        assert(table.concat(Suite:GetTestTags(), ",") == "z,a,z")
        A:GetTestTags()[1] = "changed"
        assert(table.concat(A:GetTestTags(), ",") == "z,a,z,b")
        assert(not pcall(Suite.RegisterTest, Suite, "first/x", Body))
        assert(not pcall(S.RegisterTest, S, "Q\\A", Body))
        local List = S:ListTests()
        assert(#List == 3 and List[1] == A and List[2] == B and List[3] == C)
        table.clear(List)
        assert(#S:ListTests() == 3 and Changes == 0)
        task.wait(.05)
        assert(Changes == 1)
        S:ResetTestRegistry()
        assert(#S:ListTests() == 0 and A.TimeoutSec == 2)
        assert(S:RegisterSuite("TS/One") ~= Suite)
        assert(Suite:RegisterTest("second", Body).TimeoutSec == 2)
        task.wait(.05)
        assert(Changes == 2 and #S:ListTests() == 1)
    "#);
}

#[test]
fn filters_select_a_snapshot_and_runs_are_exclusive() {
    play(r#"
        local S = game:GetService("TestService")
        local Suite = S:RegisterSuite("a", {Tags = {"shared"}})
        local Order, First = {}, true
        local A
        A = Suite:RegisterTest("Read.*", function(T, Context)
            assert(T == A and Context.ClassName == "TestExecutionContext")
            assert(not pcall(S.ResetTestRegistry, S))
            assert(not pcall(S.RunTestsAsync, S))
            if First then
                First = false
                S:RegisterTest("late", function() table.insert(Order, "C") end)
            end
            task.wait()
            T:Check({ x = { 1, 2 }, active = false }, { active = false, x = { 1, 2 } })
            T:Require(Vector3.one, Vector3.new(1,1,1))
            table.insert(Order, "A")
        end, {Tags = {"extra"}})
        Suite:RegisterTest("Read2", function(T)
            table.insert(Order, "B")
            T:Check(nil, nil)
        end)
        local Run = S:RunTestsAsync()
        local Tests = Run:GetTests()
        assert(Run.Status == Enum.TestRunStatus.Pass and Run.Total == 2 and Run.Passed == 2)
        assert(Run.Duration > 0 and Tests[1].Duration > 0 and Tests[1].PassedChecks == 2)
        assert(Tests[2].PassedChecks == 1 and Tests[1].TestId == A.TestId)
        assert(table.concat(Tests[1]:GetTestTags(), ",") == "shared,extra")
        assert(table.concat(Order) == "AB")
        table.clear(Tests)
        assert(#Run:GetTests() == 2)
        assert(S:RunTestsAsync({IncludeTags = {"absent","shared"}, Suite = "a", NamePattern = ".*"}).Total == 1)
        assert(S:RunTestsAsync({TestId = A.TestId}).Passed == 1)
        assert(S:RunTestsAsync({TestId = A.TestId, Suite = "other"}).Status == Enum.TestRunStatus.NoTests)
        assert(S:RunTestsAsync({NamePattern = "read"}).Total == 0)
        assert(S:RunTestsAsync({NamePattern = ""}).Passed == 3)
        assert(table.concat(Order) == "ABAAABC")
        assert(Run.Total == 2)
    "#);
}

#[test]
fn failed_checks_keep_values_and_require_errors_and_skips_stay_distinct() {
    let lines = play(r#"
        local S = game:GetService("TestService")
        local Reached = false
        local Case = S:RegisterTest("mismatch", function(T)
            local Data = { n = { 2 } }
            T:Check(Data, {n = {1}})
            Data.n[1] = 8
            T:Check(true, true)
            T:Require(false, true, "custom")
            Reached = true
        end)
        assert(pcall(Case.Require, Case, 1, 2))
        S:RegisterTest("boom", function() task.wait() error("boom", 0) end)
        S:RegisterTest("skip", function(_, Context) Context:Skip("why") end)
        S:RegisterTest("fail then skip", function(T, Context) T:Check(2, 1) Context:Skip("why") end)
        S:RegisterTest("skip then error", function(_, Context) pcall(Context.Skip, Context) error("later", 0) end)
        S:RegisterTest("pass", function() end)
        local Run = S:RunTestsAsync()
        assert(Run.Status == Enum.TestRunStatus.Fail and Run.Passed == 1 and Run.Failed == 4 and Run.Skipped == 1 and Run.Total == 6)
        assert(Run.Summary:match("^1 passed, 4 failed, 1 skipped %(6 total%) in %d+ms$"))
        local Results = Run:GetTests()
        local Bad = Results[1]
        assert(not Reached and Bad.Status == Enum.TestCaseStatus.Fail and Bad.FailedChecks == 2 and Bad.PassedChecks == 1)
        local Failures = Bad:GetFailures()
        assert(#Failures == 2 and Bad.UncaughtError == "")
        local First = Failures[1]
        assert(First.Line == 6 and First:GetSource() == script and First.Matcher == "equal")
        assert(First.Message == "Values are not equal" and First:GetExpected().n[1] == 1)
        First:GetActual().n[1] = 7
        assert(First:GetActual().n[1] == 2)
        assert(Failures[2].Message == "custom" and Failures[2]:GetActual() == false)
        assert(Results[2].Status == Enum.TestCaseStatus.Fail and Results[2].UncaughtError == "boom")
        assert(Results[3].Status == Enum.TestCaseStatus.Skipped and Results[3].SkipReason == "why")
        assert(Results[4].Status == Enum.TestCaseStatus.Fail and Results[4].SkipReason == "")
        assert(Results[5].Status == Enum.TestCaseStatus.Fail and Results[5].UncaughtError == "later")
        assert(S:RunTestsAsync({TestId = Results[3].TestId}).Status == Enum.TestRunStatus.Skipped)
    "#);
    assert!(lines.iter().any(|line| line.contains("4 failed, 1 skipped (6 total)")), "{lines:?}");
}

#[test]
fn timeout_stops_only_the_case_and_a_waiting_signal_can_complete() {
    play(r#"
        local S = game:GetService("TestService")
        local E = Instance.new("BindableEvent")
        local Resumed, Spawned = false, false
        S:RegisterTest("timeout", function(T)
            T:Check(true, true)
            task.delay(.08, function() Spawned = true end)
            E.Event:Wait()
            Resumed = true
        end, {TimeoutSec = .02})
        S:RegisterTest("wait", function(T)
            task.delay(.03, function() E:Fire(7) end)
            T:Require(E.Event:Wait(), 7)
        end, {TimeoutSec = 0})
        local Run = S:RunTestsAsync()
        local Tests = Run:GetTests()
        assert(Run.Status == Enum.TestRunStatus.Fail and Run.Failed == 1 and Run.Passed == 1)
        assert(Tests[1].Status == Enum.TestCaseStatus.TimedOut and Tests[1].PassedChecks == 1)
        assert(Tests[1].Duration >= .02 and Tests[1].UncaughtError == "")
        assert(Tests[2].Status == Enum.TestCaseStatus.Pass and Tests[2].PassedChecks == 1)
        task.wait(.12)
        assert(Spawned and not Resumed)
    "#);
}

#[test]
fn invalid_options_do_not_change_registration_or_leave_a_run_in_progress() {
    play(r#"
        local S = game:GetService("TestService")
        local function Body() end
        assert(not pcall(S.RegisterSuite, S, ""))
        assert(not pcall(S.RegisterTest, S, "", Body))
        assert(not pcall(S.RegisterTest, S, "a", 9))
        for _, Options in {{Tags = "x"}, {Tags = {42}}, {Tags = {bad = "x"}}, {TimeoutSec = -1},
                {TimeoutSec = "3"}, {TimeoutSec = 0/0}, {TimeoutSec = 86401}} do
            assert(not pcall(S.RegisterSuite, S, "a", Options))
            assert(not pcall(S.RegisterTest, S, "a", Body, Options))
        end
        for _, Filter in {{TestId = ""}, {Suite = ""}, {NamePattern = 42}, {IncludeTags = {}},
                {IncludeTags = true}, {IncludeTags = {false}}, {Unknown = 1}} do
            assert(not pcall(S.RunTestsAsync, S, Filter))
        end
        local Empty = S:RunTestsAsync()
        assert(Empty.Total == 0 and Empty.Status == Enum.TestRunStatus.NoTests)
        S:RegisterTest("a", Body, { TimeoutSec = 86400 })
        assert(S:RunTestsAsync().Passed == 1)
    "#);
}
