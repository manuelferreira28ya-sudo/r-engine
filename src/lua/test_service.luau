--!nocheck
-- Appended to services.luau by stubs.rs. TestService's public playtest API:
-- https://create.roblox.com/docs/reference/engine/classes/TestService
-- Registration order, filters and one run at a time are per DataModel. Build the registry and its Object
-- implementations only for runs that use it, never on a read of Enabled.

local function TestRegistry(Service)
	local Suites, Cases, ById = {}, {}, {}
	local Running, ChangedPending = false, false
	local Active

	-- A TestCase and the other handles are Objects, not Instances. As for Logger, keep their read-only
	-- properties separate from private data and return fresh arrays even when the objects in them survive a reset.
	local State = setmetatable({}, { __mode = "k" })
	local Methods = {
		TestSuite = {}, TestCase = {}, TestExecutionContext = {}, TestRunResult = {}, TestResult = {}, TestFailure = {},
	}
	local Common = {}
	local function SelfOf(Self, Class, Member)
		local Held = State[Self]
		if not Held or (Class and Held.Fields.ClassName ~= Class) then
			error(`Expected ':' not '.' calling member function {Member}`, 0)
		end
		return Held
	end
	function Common.IsA(Self, Class)
		local Name = SelfOf(Self, nil, "IsA").Fields.ClassName
		if Class == nil then error("Argument 1 missing or nil", 0) end
		return Class == Name or Class == "Object"
	end
	function Common.GetPropertyChangedSignal(Self, Key)
		local Held = SelfOf(Self, nil, "GetPropertyChangedSignal")
		if Key == nil then error("Argument 1 missing or nil", 0) end
		if Held.Fields[Key] == nil then error(`{Key} is not a valid property name.`, 0) end
		Held.Signals = Held.Signals or {}
		Held.Signals[Key] = Held.Signals[Key] or R.NewSignal(Key .. "Changed")
		return R.SignalCopy(Held.Signals[Key])
	end
	local function Index(Self, Key)
		local Held = State[Self]
		local Fields = Held.Fields
		local Name = Fields.ClassName
		if type(Key) == "string" then
			local Member = string.upper(string.sub(Key, 1, 1)) .. string.sub(Key, 2)
			if Member == "Changed" then
				Held.Changed = Held.Changed or R.NewSignal("Changed")
				return Held.Changed
			end
			local Value = Fields[Member] or Methods[Name][Member] or Common[Member]
			if Value ~= nil then return Value end
		end
		error(`{Key} is not a valid member of {Name}`, 0)
	end
	local function Assign(Self, Key)
		local Fields = State[Self].Fields
		if Fields[Key] ~= nil then error(`Unable to assign property {Key}. Property is read only`, 0) end
		error(`{Key} is not a valid member of {Fields.ClassName}`, 0)
	end
	local function ObjectName(Self)
		return State[Self].Fields.ClassName
	end
	local function Object(Class, Fields, Held)
		local Value = newproxy(true)
		local Meta = getmetatable(Value)
		Meta.__index, Meta.__newindex, Meta.__tostring = Index, Assign, ObjectName
		Meta.__metatable = "The metatable is locked"
		Fields.ClassName = Class
		Held.Fields = Fields
		State[Value] = Held
		R.Register(Value, "Object")
		return Value
	end
	for _, Class in { "TestSuite", "TestCase", "TestResult" } do
		Methods[Class].GetTestTags = function(Self)
			return table.clone(SelfOf(Self, Class, "GetTestTags").Tags)
		end
	end
	function Methods.TestRunResult.GetTests(Self)
		return table.clone(SelfOf(Self, "TestRunResult", "GetTests").Tests)
	end
	function Methods.TestResult.GetFailures(Self)
		return table.clone(SelfOf(Self, "TestResult", "GetFailures").Failures)
	end
	function Methods.TestFailure.GetActual(Self)
		return R.Copied(SelfOf(Self, "TestFailure", "GetActual").Actual)
	end
	function Methods.TestFailure.GetExpected(Self)
		return R.Copied(SelfOf(Self, "TestFailure", "GetExpected").Expected)
	end
	function Methods.TestFailure.GetSource(Self)
		return SelfOf(Self, "TestFailure", "GetSource").Source
	end

	local function Changed()
		if R.StudioTestReport then R.StudioTestReport.registryChanged = true end
		if ChangedPending then return end
		ChangedPending = true
		game:GetService("RunService").Heartbeat:Once(function()
			ChangedPending = false
			R.FireEvent(Service, "TestRegistryChanged")
		end)
	end

	local function Tags(Value, Key)
		if type(Value) ~= "table" then error(`{Key} must be an array of strings`, 0) end
		local Count, List = 0, {}
		for Index, Tag in next, Value do
			if type(Index) ~= "number" or Index % 1 ~= 0 or Index < 1 or Index > rawlen(Value) or type(Tag) ~= "string" then
				error(`{Key} must be an array of strings`, 0)
			end
			List[Index] = Tag
			Count += 1
		end
		if Count ~= rawlen(Value) then error(`{Key} must be an array of strings`, 0) end
		return List
	end
	local function Settings(Given, Default)
		if Given == nil then return {}, Default end
		local List = rawget(Given, "Tags")
		local Limit = rawget(Given, "TimeoutSec")
		if Limit == nil then Limit = Default end
		if type(Limit) ~= "number" or not (Limit >= 0 and Limit <= 86400) then
			error("TimeoutSec must be a number between 0 and 86400", 0)
		end
		return if List == nil then {} else Tags(List, "Tags"), Limit
	end
	local function SameTags(A, B)
		if #A ~= #B then return false end
		A = table.clone(A)
		table.sort(A)
		table.sort(B)
		for I, Tag in A do
			if B[I] ~= Tag then return false end
		end
		return true
	end

	local Registry = {}
	function Registry.RegisterSuite(Name, Given)
		Name = tostring(Name)
		if Name == "" then error("TestService:RegisterSuite: the suite name must not be empty.", 0) end
		local Old = Suites[Name]
		if Old and (Given == nil or not next(Given)) then return Old end
		local List, Limit = Settings(Given, 30)
		if Old then
			if Limit ~= Old.TimeoutSec or not SameTags(State[Old].Tags, List) then
				error(`Suite '{Name}' is already registered with different options`, 0)
			end
			return Old
		end
		local Suite = Object("TestSuite", { SuiteName = Name, TimeoutSec = Limit }, { Tags = List })
		Suites[Name] = Suite
		Changed()
		return Suite
	end
	-- Measured in Studio 0.750.0.7502041: one slash separates the two escaped names, tags in
	-- registration order, duplicates in the suite kept, an inherited tag not added a second time.
	local function Escape(Name)
		return (string.gsub(Name, "[\\/]", "\\%0"))
	end
	local function Register(Suite, Name, Callback, Given)
		if type(Callback) ~= "function" then error("Test callback must be a function", 0) end
		if Name == "" then error("Test name must not be empty", 0) end
		local Group = if Suite then Suite.SuiteName else "Default"
		local Id = Escape(Group) .. "/" .. Escape(Name)
		if ById[Id] then error(`RegisterTest: duplicate TestId '{Id}'`, 0) end
		local Own, Limit = Settings(Given, if Suite then Suite.TimeoutSec else 30)
		local List = if Suite then table.clone(State[Suite].Tags) else {}
		for _, Tag in Own do
			if not table.find(List, Tag) then table.insert(List, Tag) end
		end
		local Case = Object("TestCase", { SuiteName = Group, TestName = Name, TestId = Id, TimeoutSec = Limit }, { Tags = List })
		ById[Id] = { Callback = Callback, Registrar = coroutine.running() }
		table.insert(Cases, Case)
		Changed()
		return Case
	end
	function Registry.RegisterTest(Name, Callback, Given)
		return Register(nil, tostring(Name), Callback, Given)
	end
	function Methods.TestSuite.RegisterTest(Self, Name, Callback, Given)
		SelfOf(Self, "TestSuite", "RegisterTest")
		if Given ~= nil then Cast.Dictionary(Given, 3) end
		if Callback == nil then error("Argument 2 missing or nil", 0) end
		if type(Callback) ~= "function" then error(`Unable to cast {CastName(Callback)} to Function`, 0) end
		return Register(Self, StringParam.Read(Name, 1), Callback, Given)
	end
	function Registry.ListTests()
		return table.clone(Cases)
	end
	local function Busy()
		if not Running then return false end
		local Status = coroutine.status(Running)
		if Status == "dead" or Status == "suspended" and not R.CanResume(Running) then
			-- A script stopped while its tests were in flight. Drop its lock, and stop only the
			-- parked case itself. Work started by a callback has its own lifetime.
			if Active and Active.Thread and R.CanResume(Active.Thread) then task.cancel(Active.Thread) end
			Running, Active = false, nil
			return false
		end
		return true
	end
	function Registry.ResetTestRegistry()
		if Busy() then error("Cannot reset the test registry while a run is in progress", 0) end
		Suites, Cases, ById = {}, {}, {}
		Changed()
	end

	-- Studio 0.750 compares table contents before encoding failure snapshots. Copying first loses
	-- dictionary entries in a mixed array, sparse indices and values such as threads. Compare raw
	-- keys, including nested tables. Memoize pairs so a shared or cyclic subgraph is visited once.
	local function Equal(A, B, Seen, Depth)
		if type(A) ~= "table" or type(B) ~= "table" or typeof(A) ~= "table" or typeof(B) ~= "table" then
			return A == B
		end
		if rawequal(A, B) then return true end
		if Depth > 200 then error("TestCase comparison exceeded the supported table depth", 0) end
		local Matches = Seen[A]
		if not Matches then
			Matches = {}
			Seen[A] = Matches
		elseif Matches[B] then
			return true
		end
		Matches[B] = true
		for Key, Value in next, A do
			if not Equal(Value, rawget(B, Key), Seen, Depth + 1) then return false end
		end
		for Key in next, B do
			if rawget(A, Key) == nil then return false end
		end
		return true
	end
	local function Snapshot(Value)
		local Ok, Copy = pcall(R.Copied, Value)
		if Ok then return Copy end
		-- A cycle in an offending table is reported as "<table>" on a failure.
		return "<" .. typeof(Value) .. ">"
	end
	local function Check(Self, Actual, Expected, Message, Required)
		SelfOf(Self, "TestCase", if Required then "Require" else "Check")
		if not Active or Active.Case ~= Self or Active.Ok ~= nil then
			if R.StudioTestReport then R.StudioTestReport.lateCheck = true end
			return
		end
		Message = Cast.string(Message, 3, "")
		if Equal(Actual, Expected, {}, 0) then
			Active.Passed += 1
			return
		end
		local Source, Line = R.TestLocation()
		local Failure = Object("TestFailure", {
			Line = Line, StackTrace = "", Matcher = "equal", Message = if Message == "" then "Values are not equal" else Message,
		}, { Actual = Snapshot(Actual), Expected = Snapshot(Expected), Source = Source })
		table.insert(Active.Failures, Failure)
		if Required then
			Active.Abort = "Require failed: values are not equal"
			error(Active.Abort, 0)
		end
	end
	function Methods.TestCase.Check(Self, Actual, Expected, Message)
		Check(Self, Actual, Expected, Message, false)
	end
	function Methods.TestCase.Require(Self, Actual, Expected, Message)
		Check(Self, Actual, Expected, Message, true)
	end
	function Methods.TestExecutionContext.Skip(Self, Reason)
		SelfOf(Self, "TestExecutionContext", "Skip")
		Reason = Cast.string(Reason, 1, "")
		local Message = `Test skipped: {Reason}`
		if Active and Active.Context == Self then
			Active.Skip = Reason
			Active.Abort = Message
		end
		error(Message, 0)
	end

	local function Matches(Case, Filter)
		if Filter.TestId and Case.TestId ~= Filter.TestId then return false end
		if Filter.Suite and Case.SuiteName ~= Filter.Suite then return false end
		if Filter.NamePattern and not string.find(Case.TestName, Filter.NamePattern, 1, true) then return false end
		if Filter.IncludeTags then
			for _, Tag in Filter.IncludeTags do
				if table.find(State[Case].Tags, Tag) then return true end
			end
			return false
		end
		return true
	end
	local function SelectTests(Given)
		if not Given then return table.clone(Cases) end
		local Filter = {}
		for Key, Value in next, Given do
			if Key == "IncludeTags" then
				Filter.IncludeTags = Tags(Value, Key)
				if #Filter.IncludeTags == 0 then
					error("TestService:RunTestsAsync: filter field 'IncludeTags' must not be empty.", 0)
				end
			elseif Key == "TestId" or Key == "Suite" or Key == "NamePattern" then
				if type(Value) ~= "string" then
					error(`TestService:RunTestsAsync: filter field '{Key}' must be a string.`, 0)
				elseif Key ~= "NamePattern" and Value == "" then
					error(`TestService:RunTestsAsync: filter field '{Key}' must not be empty.`, 0)
				end
				Filter[Key] = Value
			else
				error(`TestService:RunTestsAsync: unknown filter field '{Key}'.`, 0)
			end
		end
		local Selected = {}
		for _, Case in Cases do
			if Matches(Case, Filter) then table.insert(Selected, Case) end
		end
		return Selected
	end

	-- One fresh scheduler resumption per case. Long chains of successful callbacks must neither
	-- consume the next one's script budget nor exhaust the scheduler's nested task.defer limit.
	local function Execute(Callback, Attempt)
		Attempt.Ok, Attempt.Error = pcall(Callback, Attempt.Case, Attempt.Context)
		Attempt.Finished = os.clock()
	end
	local function RunCase(Case)
		local Registered = ById[Case.TestId]
		local Attempt = { Case = Case, Context = Object("TestExecutionContext", {}, {}), Failures = {}, Passed = 0 }
		local Limit = Case.TimeoutSec
		local Started = os.clock()
		Active = Attempt
		local Done, Thread = R.RunAs(Registered.Registrar, Execute, Registered.Callback, Attempt)
		if not Done then
			Attempt.Thread = Thread
			while Attempt.Ok == nil and R.CanResume(Thread) do
				if Limit > 0 and os.clock() - Started >= Limit then
					Attempt.TimedOut = true
					task.cancel(Thread)
					break
				end
				task.wait()
			end
		end
		Active = nil
		local Duration = (Attempt.Finished or os.clock()) - Started
		local Status = Enum.TestCaseStatus.Pass
		local Uncaught = ""
		if Attempt.TimedOut or (Limit > 0 and Duration > Limit) then
			Status = Enum.TestCaseStatus.TimedOut
		elseif Attempt.Ok == nil then
			Status = Enum.TestCaseStatus.Fail
			Uncaught = "Test callback terminated without returning"
		elseif not Attempt.Ok and (not Attempt.Abort or Attempt.Error ~= Attempt.Abort) then
			Status = Enum.TestCaseStatus.Fail
			Uncaught = if type(Attempt.Error) == "string" then Attempt.Error else "Test callback raised a non-string error"
		elseif #Attempt.Failures > 0 then
			Status = Enum.TestCaseStatus.Fail
		elseif Attempt.Skip then
			Status = Enum.TestCaseStatus.Skipped
		end
		return Object("TestResult", {
			TestId = Case.TestId, SuiteName = Case.SuiteName, TestName = Case.TestName, Status = Status,
			Duration = Duration, PassedChecks = Attempt.Passed, FailedChecks = #Attempt.Failures,
			SkipReason = if Status == Enum.TestCaseStatus.Skipped then Attempt.Skip else "", UncaughtError = Uncaught,
		}, { Tags = State[Case].Tags, Failures = Attempt.Failures })
	end

	local function Run(Selected)
		local Started, Results = os.clock(), {}
		local Passed, Failed, Skipped = 0, 0, 0
		local Yielded = true
		for _, Case in Selected do
			if not Yielded then task.wait() end
			local Frame = time()
			local Result = RunCase(Case)
			Yielded = time() ~= Frame
			table.insert(Results, Result)
			if Result.Status == Enum.TestCaseStatus.Pass then
				Passed += 1
			elseif Result.Status == Enum.TestCaseStatus.Skipped then
				Skipped += 1
			else
				Failed += 1
			end
		end
		local Total = #Results
		local Status = if Failed > 0 then Enum.TestRunStatus.Fail elseif Passed > 0 then Enum.TestRunStatus.Pass
			elseif Total == 0 then Enum.TestRunStatus.NoTests else Enum.TestRunStatus.Skipped
		local Duration = os.clock() - Started
		local Summary = `{Passed} passed, {Failed} failed, {Skipped} skipped ({Total} total) in {math.floor(Duration * 1000)}ms`
		R.LogLine("print", Summary, nil)
		for _, Result in Results do
			if Result.Status == Enum.TestCaseStatus.TimedOut then
				R.LogLine("print", `{Result.TestId}: timed out`, nil)
			elseif Result.Status == Enum.TestCaseStatus.Fail then
				local First = State[Result].Failures[1]
				local Why = if Result.UncaughtError ~= "" then Result.UncaughtError elseif First then First.Message else "failed"
				R.LogLine("print", `{Result.TestId}: {Why}`, nil)
			end
		end
		return Object("TestRunResult", {
			Status = Status, Duration = Duration, Summary = Summary, Total = Total, Passed = Passed, Failed = Failed, Skipped = Skipped,
		}, { Tests = Results })
	end
	function Registry.RunTestsAsync(Filter)
		if Busy() then error("TestService:RunTestsAsync: a test run is already in progress.", 0) end
		if not coroutine.isyieldable() then error("thread is not yieldable", 0) end
		local Selected = SelectTests(Filter)
		Running = coroutine.running()
		task.wait()
		local Ok, Result = pcall(Run, Selected)
		Running, Active = false, nil
		if not Ok then error(Result, 0) end
		return Result
	end
	return Registry
end

do
	local Registry
	local function Enabled(Service)
		return R.PlayTest and Service.Parent == game
	end
	Getter("TestService", "Enabled", Enabled)
	for _, Name in { "RegisterSuite", "RegisterTest", "ListTests", "ResetTestRegistry", "RunTestsAsync" } do
		Method("TestService", Name, function(Service, ...)
			if not Enabled(Service) then error(`TestService:{Name}: tests are only available during a Studio playtest.`, 0) end
			Registry = Registry or TestRegistry(Service)
			return Registry[Name](...)
		end)
	end
end

return true
