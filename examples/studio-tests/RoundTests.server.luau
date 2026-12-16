local Tests = game:GetService("TestService")
if not Tests.Enabled then return end

local Shared = game:GetService("ReplicatedStorage")
local Paths = game:GetService("PathfindingService")
local Suite = Tests:RegisterSuite("Round", { TimeoutSec = 2 })

local round = Instance.new("Folder")
round.Name = "RoundState"
round:SetAttribute("Round", 1)
round.Parent = Shared

Suite:RegisterTest("Server started", function(test)
	test:Check(game:GetService("RunService"):IsServer(), true)
	test:Check(round:GetAttribute("Round"), 1)
end, { Tags = { "smoke" } })

Suite:RegisterTest("Deferred reward", function(test)
	local changed = Instance.new("BindableEvent")
	task.defer(function()
		changed:Fire({ gems = 3, completed = true })
	end)
	local result = changed.Event:Wait()
	changed:Destroy()
	test:Check(result, { gems = 3, completed = true })
end)

Suite:RegisterTest("Walk around a wall", function(test)
	local floor = Instance.new("Part")
	floor.Anchored = true
	floor.Size = Vector3.new(100, 2, 60)
	floor.Position = Vector3.new(0, 99, 500)
	floor.Parent = workspace

	local wall = Instance.new("Part")
	wall.Anchored = true
	wall.Size = Vector3.new(3, 18, 18)
	wall.Position = Vector3.new(0, 109, 500)
	wall.Parent = workspace

	local path = Paths:CreatePath({ AgentCanJump = false })
	path:ComputeAsync(Vector3.new(-15, 102, 500), Vector3.new(15, 102, 500))
	local status, points = path.Status, path:GetWaypoints()
	path:Destroy()
	wall:Destroy()
	floor:Destroy()
	test:Require(status, Enum.PathStatus.Success)
	local detoured = false
	for _, point in points do
		if math.abs(point.Position.Z - 500) > 9 then detoured = true end
	end
	test:Check(detoured, true, "The walk must leave the width of the wall")
end)
