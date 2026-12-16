# Run a Studio test suite offline

This fork of [Anime-Vanguards/r-engine](https://github.com/Anime-Vanguards/r-engine) adds an offline runner for [TestService](https://create.roblox.com/docs/reference/engine/classes/TestService) playtests. It starts normal server and client scripts and reads test results from each DataModel. It never needs a Roblox account or a published place.

## Try the included project

Build with `cargo build --release --locked` from the repository root. The following commands run the [example](../examples/studio-tests/default.project.json) with two client profiles. On Windows the binary is `target/release/r-engine.exe`.

```sh
target/release/r-engine run --offline --studio-tests --rojo examples/studio-tests/default.project.json --client-profile examples/studio-tests/clients.json --expect-tests 7 --seconds 3 --unemulated error
target/release/r-engine run --offline --studio-tests --rojo examples/studio-tests/default.project.json --client-profile examples/studio-tests/clients.json --test-filter examples/studio-tests/smoke.json --expect-tests 3 --seconds 3 --unemulated error
```

The [server](../examples/studio-tests/RoundTests.server.luau) registers three cases. It checks startup, waits for a deferred event and finds a walk around a wall. The [client](../examples/studio-tests/PlayerTests.client.luau) checks a replicated attribute and restores a navigation setting after changing it. Two clients run those same two cases independently, giving seven cases in all. Filtering by `smoke` selects one case per side.

The project can also be built with Rojo and opened locally in Studio. In a Play session, run `print(game:GetService("TestService"):RunTestsAsync().Summary)` on the server and then on the client. On 2026-12-16 Studio 0.751.0.7511587 passed three server and two client cases. The filtered run passed one per side. These counts describe the example only.

## Test your own project

Register tests from scripts that normally start in Play. `--studio-tests` supplies the call to `RunTestsAsync`. Scripts that launch their own run should leave registration and execution separate so two runs cannot overlap.

```lua
local tests = game:GetService("TestService")
if not tests.Enabled then return end

local suite = tests:RegisterSuite("Inventory", { Tags = { "smoke" }, TimeoutSec = 2 })
suite:RegisterTest("Starter slots", function(test)
	local slots = { "map", "compass" }
	test:Require(#slots, 2)
	test:Check(slots[1], "map", "The map belongs in the first slot")
end)
```

| Option | Effect |
| --- | --- |
| `--studio-tests` | Selects loopback Studio Play with a server and one or more clients. Incompatible with `record`, `--harness`, edit mode and a standalone client or server. |
| `--rojo project/default.project.json` | Starts a local Rojo project. A saved place can be supplied with `--roots empty-folder --snapshot place.rbxlx` using an existing empty directory. |
| `--test-delay 0.1` | Waits this many virtual seconds after startup before selecting tests. Increase it for delayed registration. |
| `--test-filter filter.json` | Accepts a JSON object or a path to one. Combine `TestId`, `Suite`, `NamePattern` (literal substring) and `IncludeTags` (any tag in a nonempty list). |
| `--expect-tests 7` | Requires exactly seven selected cases across all sides, including skipped cases. Use a known count to catch a script that never registered its tests. |
| `--seconds 3` | Limits the complete session in virtual seconds. Include boot time and time for each case to run. This differs from a case's `TimeoutSec` and the VM's per-resumption `--script-timeout`. |
| `--physics on` | Enables rigid bodies and movement. Geometry queries and the walking path search also work with physics off. |
| `--unemulated error` | Treats a call to an unsupported member as an error. By default the engine reports such calls in its output. |

The JSON on standard output includes `studioTests.total`, `passed`, `failed`, `skipped` and `sides`. Each side has a role, status and cases. Clients also have a user ID. A failed check records its message, line and matcher. The runner omits arbitrary actual and expected objects from the JSON. Test scripts can inspect them on the original failure object.

A nonzero exit signals a failed case, an unhandled script error, a timeout, a run that did not finish, a late check or registration, a count mismatch, or no passing cases. A side without registrations is allowed, so a client-only or server-only suite can run. Wait for deferred assertions before returning. A successful session does not prove that all of a game's paths ran or that assets rendered correctly.

## Exercise a receipt handler

A separate **server harness** can deliver synthetic receipts to [MarketplaceService](https://create.roblox.com/docs/reference/engine/classes/MarketplaceService). A harness replaces normal startup. Import the code under test from the harness and leave off `--studio-tests`.

```sh
target/release/r-engine run --offline --run-context server --rojo examples/studio-tests/default.project.json --harness examples/receipts.luau --seconds 2 --unemulated error
```

[The harness](../examples/receipts.luau) registers one product, simulates a retry and verifies the decision after disconnecting. A filtered handler takes priority over a catch-all. When neither exists for a developer product, the harness can use a legacy `ProcessReceipt` callback. No purchase takes place, no balance changes and no retry is sent automatically. This tests local handler logic. Receipt delivery guarantees and transactions across servers still need separate testing.

See [the engine contract](engine.md) for measurements and remaining limitations.
