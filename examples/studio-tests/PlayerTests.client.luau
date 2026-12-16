local Tests = game:GetService("TestService")
if not Tests.Enabled then return end

local Suite = Tests:RegisterSuite("Player", { TimeoutSec = 3 })
local Input = game:GetService("UserInputService")

Suite:RegisterTest("Round replicated", function(test)
	local state = game:GetService("ReplicatedStorage"):WaitForChild("RoundState", 2)
	test:Require(state ~= nil, true, "The server should publish RoundState")
	test:Check(state:GetAttribute("Round"), 1)
	test:Check(game:GetService("RunService"):IsClient(), true)
end, { Tags = { "smoke" } })

Suite:RegisterTest("Navigation toggle", function(test)
	local pad = Enum.UserInputType.Gamepad1
	local enabled = Input:IsNavigationGamepad(pad)
	Input:SetNavigationGamepad(pad, not enabled)
	local changed = Input:IsNavigationGamepad(pad)
	Input:SetNavigationGamepad(pad, enabled)
	test:Check(changed, not enabled)
	test:Check(Input:IsNavigationGamepad(pad), enabled)
end)
