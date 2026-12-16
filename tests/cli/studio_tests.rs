//! The runner must boot normal scripts. Neither an empty registry nor a log line is a successful test.
//! These are synthetic projects. No purchase, external service or network is involved.

use std::{path::PathBuf, process::Command};
use serde_json::Value;

struct Project(PathBuf);

impl Project {
    fn new(server: &str, client: &str) -> Self {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("r-engine-studio-tests-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("default.project.json"), r#"{
            "name": "Tests",
            "tree": {
                "$className": "DataModel",
                "ServerScriptService": { "$className": "ServerScriptService", "Server": { "$path": "Server.server.luau" } },
                "StarterPlayer": { "$className": "StarterPlayer", "StarterPlayerScripts": {
                    "$className": "StarterPlayerScripts", "Client": { "$path": "Client.client.luau" }
                } }
            }
        }"#).unwrap();
        std::fs::write(root.join("Server.server.luau"), server).unwrap();
        std::fs::write(root.join("Client.client.luau"), client).unwrap();
        Self(root)
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_r-engine"));
        command.env("R_INTERFACE_STATE_DIR", self.0.join("state"));
        command.args(["run", "--offline", "--rojo"]).arg(self.0.join("default.project.json"));
        command
    }

    fn run(&self, extra: &[&str], code: i32) -> Value {
        let done = self.command().args(extra).output().unwrap();
        let printed: Value = serde_json::from_slice(&done.stdout).unwrap_or_else(|_| panic!("no JSON: {}", String::from_utf8_lossy(&done.stderr)));
        assert_eq!(done.status.code(), Some(code), "{printed}");
        printed
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn studio_tests_boot_server_and_every_client_and_apply_filters() {
    let project = Project::new(r#"
        local Suite = game:GetService("TestService"):RegisterSuite("Shared", {Tags = {"server"}})
        Suite:RegisterTest("startup", function(T)
            task.wait()
            T:Check(script.Name, "Server")
            T:Check(#game.Players:GetPlayers(), 2)
        end)
        Suite:RegisterTest("optional", function(_, C) C:Skip("offline") end)
    "#, r#"
        game:GetService("TestService"):RegisterTest("client", function(T)
            T:Require(script.Parent, game.Players.LocalPlayer.PlayerScripts)
        end, {Tags = {"client"}})
    "#);
    let roster = r#"[{"identity":{"userId":11,"name":"First"}},{"identity":{"userId":12,"name":"Second"}}]"#;
    let summary = project.run(&["--studio-tests", "--seconds", "0.5", "--client-profile", roster], 0);
    let report = &summary["studioTests"];
    assert_eq!(summary["status"], "ok");
    assert_eq!(summary["runContext"], "loopback");
    assert_eq!(report["total"], 4);
    assert_eq!(report["passed"], 3);
    assert_eq!(report["skipped"], 1);
    let sides = &report["sides"];
    assert_eq!(sides[0]["side"], "server");
    assert_eq!(sides[0]["cases"][0]["passedChecks"], 2);
    assert_eq!(sides[0]["cases"][1]["skipReason"], "offline");
    assert_eq!(sides[1]["userId"], 11);
    assert_eq!(sides[2]["userId"], 12);
    assert_eq!(sides[2]["cases"][0]["failures"], serde_json::json!([]));
    let filtered = project.run(&["--studio-tests", "--seconds", "0.5", "--client-profile", roster, "--test-filter", r#"{"IncludeTags":["client"]}"#], 0);
    assert_eq!(filtered["studioTests"]["passed"], 2);
    assert_eq!(filtered["studioTests"]["sides"][0]["cases"], serde_json::json!([]));
    assert_eq!(filtered["studioTests"]["sides"][0]["status"], "NoTests");
}

#[test]
fn studio_tests_return_nonzero_and_identify_failed_timed_out_and_unfinished_cases() {
    let project = Project::new(r#"
        local S = game:GetService("TestService")
        S:RegisterTest("failing", function(T) T:Check({1}, {2}, "incorrect list") end)
        S:RegisterTest("slow", function() task.wait(2) end, {TimeoutSec = 0.1})
    "#, r#"
        game:GetService("TestService"):RegisterTest("client", function() error("client test broke", 0) end)
    "#);
    let summary = project.run(&["--studio-tests", "--seconds", "0.6"], 1);
    assert_eq!(summary["status"], "error");
    assert_eq!(summary["studioTests"]["failed"], 3);
    let sides = &summary["studioTests"]["sides"];
    assert_eq!(sides[0]["cases"][0]["failures"][0]["message"], "incorrect list");
    assert_eq!(sides[0]["cases"][1]["status"], "TimedOut");
    assert_eq!(sides[1]["cases"][0]["uncaughtError"], "client test broke");
    let unfinished = project.run(&["--studio-tests", "--seconds", "0.05"], 1);
    assert!(unfinished["failure"].as_str().unwrap().contains("did not finish"));
}

#[test]
fn studio_tests_reject_empty_skipped_errored_or_incomplete_sessions() {
    for server in [
        r#"print("1 passed, 0 failed, 0 skipped (1 total) in 0ms")"#,
        r#"game:GetService("TestService"):RegisterTest("skipped", function(_, C) C:Skip() end)"#,
        r#"game:GetService("TestService"):RegisterTest("ok", function() end) error("setup failed")"#,
    ] {
        let summary = Project::new(server, "").run(&["--studio-tests", "--seconds", "0.5"], 1);
        assert_eq!(summary["status"], "error");
    }
    let project = Project::new(r#"
        local S = game:GetService("TestService")
        S:RegisterTest("early", function() end)
        task.wait(0.25)
        S:RegisterTest("late", function() end)
    "#, "");
    let late = project.run(&["--studio-tests", "--seconds", "0.6"], 1);
    assert_eq!(late["studioTests"]["sides"][0]["registryChanged"], true);
    let delayed = project.run(&["--studio-tests", "--test-delay", "0.35", "--seconds", "0.6"], 0);
    assert_eq!(delayed["studioTests"]["passed"], 2);
    std::fs::write(project.0.join("filter.json"), r#"{"NamePattern":"late"}"#).unwrap();
    let filtered = project.run(&["--studio-tests", "--test-delay", "0.35", "--seconds", "0.6", "--test-filter", project.0.join("filter.json").to_str().unwrap()], 0);
    assert_eq!(filtered["studioTests"]["total"], 1);
    assert_eq!(filtered["studioTests"]["sides"][0]["cases"][0]["name"], "late");
}

#[test]
fn studio_tests_refuse_conflicts_and_malformed_filters() {
    let project = Project::new("", "");
    for options in [
        &["--studio-tests", "--harness", "file.luau"][..],
        &["--studio-tests", "--run-context", "server"],
        &["--studio-tests", "--studio", "false"],
        &["--studio-tests", "--mode", "edit"],
        &["--test-delay", "0"],
        &["--studio-tests", "--test-delay", "NaN"],
        &["--studio-tests", "--test-delay", "-1"],
        &["--studio-tests", "--test-filter"],
        &["--studio-tests", "--test-filter", r#"{"Tag":["x"]}"#],
        &["--studio-tests", "--test-filter", r#"{"IncludeTags":[]}"#],
    ] {
        let done = project.command().args(options).output().unwrap();
        assert!(!done.status.success(), "{options:?}");
        assert!(String::from_utf8_lossy(&done.stderr).contains("--"), "{options:?}");
    }
}

#[test]
fn server_harness_can_exercise_receipts_and_retry_decisions_offline() {
    let project = Project::new("", "");
    let file = project.0.join("receipts.luau");
    std::fs::write(&file, r#"
return function(Context)
    local M = game:GetService("MarketplaceService")
    local D = Enum.ReceiptDecision
    local Kind = Enum.ReceiptType.DeveloperProduct
    local Deliver = Context.DeliverReceipt
    local Receipt = {PurchaseId = "synthetic-1", ProductId = 12, PlayerId = 55}
    assert(typeof(Deliver) == "function" and Deliver(Kind, Receipt) == D.NotProcessedYet)
    assert(_G.DeliverReceipt == nil and not pcall(function() return M.DeliverReceipt end))
    local Catch = M:BindReceiptHandler(Kind, function(R)
        return D.NotProcessedYet
    end)
    local Attempts = 0
    local Specific = M:BindReceiptHandler("DeveloperProduct", function(R)
        assert(R.PurchaseId == "synthetic-1" and R.ProductId == 12 and R.PlayerId == 55)
        R.ProductId = 50
        Attempts += 1
        task.wait()
        return if Attempts == 1 then D.NotProcessedYet else D.Processed
    end, {12})
    assert(Deliver(Kind, Receipt) == D.NotProcessedYet)
    assert(Deliver(Kind, Receipt) == D.Processed and Attempts == 2 and Receipt.ProductId == 12)
    Specific:Disconnect()
    assert(Deliver(Kind, Receipt) == D.NotProcessedYet)
    Catch:Disconnect()
    local Wrong = M:BindReceiptHandler(Kind, function() return true end)
    assert(not pcall(Deliver, Kind, Receipt))
    Wrong:Disconnect()
    local Crashed = M:BindReceiptHandler(Kind, function() error("retry later", 0) end)
    local Ok, Err = pcall(Deliver, Kind, Receipt)
    assert(not Ok and string.find(Err, "retry later", 1, true))
    Crashed:Disconnect()
    M:BindReceiptHandler("RobuxTransferSender", function() return D.Processed end)
    assert(Deliver(Enum.ReceiptType.RobuxTransferSender, {}) == D.Processed)
    assert(Deliver(Enum.ReceiptType.RobuxTransferReceiver, {}) == D.NotProcessedYet)
    print("receipt callbacks complete")
end
"#).unwrap();
    let result = project.run(&["--harness", file.to_str().unwrap(), "--run-context", "server", "--unemulated", "error", "--seconds", "0.5"], 0);
    assert_eq!(result["status"], "ok");
    assert_eq!(result["errors"], 0);
    assert!(result["output"].as_array().unwrap().iter().any(|entry| entry["message"] == "receipt callbacks complete"));
}

#[test]
fn studio_tests_cannot_pass_lossy_tables_or_a_service_failure() {
    let bad = Project::new(r#"
        local S = game:GetService("TestService")
        S:RegisterTest("tables", function(T)
            T:Check({"one", Coins = 5}, {"one", Coins = 500})
            T:Check({[1] = "one", [3] = 3}, {[1] = "one", [3] = 4})
            T:Check({a = coroutine.running()}, {})
            T:Check({inner = {1, extra = false}}, {inner = {1, extra = true}})
            T:Check({[1] = "one"}, {["1"] = "one"})
            T:Check({"one", Coins = 5}, {"one", Coins = 5})
            local cycle = {}
            cycle.link = cycle
            T:Check(cycle, cycle)
            T:Require(1, 2, "line with bad byte \255")
        end)
    "#, "").run(&["--studio-tests", "--seconds", "0.5"], 1);
    let case = &bad["studioTests"]["sides"][0]["cases"][0];
    assert_eq!(case["passedChecks"], 2);
    assert_eq!(case["failedChecks"], 6);
    assert_eq!(case["failures"][5]["message"], "line with bad byte \u{fffd}");
    for method in [r#"S:Fail("bad")"#, r#"S:Require(false, "bad")"#] {
        let project = Project::new(&format!(r#"
            local S = game:GetService("TestService")
            S:RegisterTest("service", function(T)
                {method}
                T:Check(1, 1)
            end)
        "#), "");
        let summary = project.run(&["--studio-tests", "--seconds", "0.5"], 1);
        // Studio: service failures do not abort the current callback or increment TestCase.FailedChecks.
        assert_eq!(summary["studioTests"]["passed"], 1);
        assert!(summary["errors"].as_u64().unwrap() > 0);
    }
}

#[test]
fn studio_tests_do_not_exhaust_the_deferred_queue_or_skip_an_expected_side() {
    let project = Project::new(r#"
        local S = game:GetService("TestService")
        for i = 1, 90 do
            S:RegisterTest("async" .. i, function(T)
                local E = Instance.new("BindableEvent")
                task.defer(function() E:Fire(i) end)
                T:Check(E.Event:Wait(), i)
                E:Destroy()
            end)
        end
    "#, "");
    let summary = project.run(&["--studio-tests", "--seconds", "5", "--expect-tests", "90"], 0);
    assert_eq!(summary["studioTests"]["passed"], 90);
    assert_eq!(summary["errors"], 0);
    let short = project.run(&["--studio-tests", "--seconds", "5", "--expect-tests", "91"], 1);
    assert!(short["failure"].as_str().unwrap().contains("found 90"));
    let delayed = Project::new(r#"
        game:GetService("TestService"):RegisterTest("late", function(T)
            task.delay(0.1, function() T:Check(true, false) end)
        end)
    "#, "").run(&["--studio-tests", "--seconds", "0.6"], 1);
    assert_eq!(delayed["studioTests"]["sides"][0]["lateCheck"], true);
}

#[test]
fn receipt_delivery_handles_legacy_callbacks_long_runs_and_unfinished_handlers() {
    let project = Project::new("", "");
    let file = project.0.join("receipts.luau");
    let run = |source: &str, code| {
        std::fs::write(&file, source).unwrap();
        project.run(&["--harness", file.to_str().unwrap(), "--run-context", "server", "--unemulated", "error", "--seconds", "4"], code)
    };
    let summary = run(r#"
        return function(Context)
            local M = game:GetService("MarketplaceService")
            local Kind = Enum.ReceiptType.DeveloperProduct
            local D = Enum.ReceiptDecision
            local Count = 0
            M.ProcessReceipt = function(Info)
                assert(Info.ProductId == 7)
                Count += 1
                local E = Instance.new("BindableEvent")
                task.defer(function() E:Fire() end)
                E.Event:Wait()
                E:Destroy()
                if Count == 1 then return Enum.ProductPurchaseDecision.NotProcessedYet end
                return Enum.ProductPurchaseDecision.PurchaseGranted
            end
            for i = 1, 90 do
                local Result = Context.DeliverReceipt(Kind, {ProductId = 7})
                assert(Result == (if i == 1 then D.NotProcessedYet else D.Processed))
            end
            assert(Count == 90)
            print("all handled")
        end
    "#, 0);
    assert_eq!(summary["errors"], 0);
    assert!(summary["output"].as_array().unwrap().iter().any(|entry| entry["message"] == "all handled"));
    let cut = run(r#"
        return function(Context)
            local Kind = Enum.ReceiptType.DeveloperProduct
            game:GetService("MarketplaceService"):BindReceiptHandler(Kind, function() task.wait(9) end)
            Context.DeliverReceipt(Kind, {ProductId = 1})
        end
    "#, 1);
    assert!(cut["failure"].as_str().unwrap().contains("receipt handler"));
}

#[test]
fn destroying_the_script_of_a_yielded_receipt_does_not_strand_the_caller() {
    let project = Project::new(r#"
        game:GetService("MarketplaceService"):BindReceiptHandler(Enum.ReceiptType.DeveloperProduct, function()
            task.delay(0.03, function() script:Destroy() end)
            task.wait(10)
            error("stopped handler resumed")
        end)
        workspace:SetAttribute("HandlerReady", true)
    "#, "");
    let file = project.0.join("receipts.luau");
    std::fs::write(&file, r#"
        return {
            Server = function(Context)
                local Scripts = game:GetService("ServerScriptService")
                Scripts.Server:Clone().Parent = Scripts
                task.wait(0.1)
                assert(workspace:GetAttribute("HandlerReady"))
                local Ok, Err = pcall(Context.DeliverReceipt, Enum.ReceiptType.DeveloperProduct, {ProductId = 5})
                assert(not Ok and string.find(Err, "stopped before returning", 1, true), tostring(Err))
                print("caller resumed")
            end,
            Client = function(Context)
                assert(Context.DeliverReceipt == nil)
            end,
        }
    "#).unwrap();
    let result = project.run(&["--harness", file.to_str().unwrap(), "--run-context", "loopback", "--seconds", "1"], 0);
    assert_eq!(result["errors"], 0);
    assert!(result["output"].as_array().unwrap().iter().any(|entry| entry["message"] == "caller resumed"));
}
