-- Run with --physics on in an empty place. This sample makes its own ground.
return function()
	local terrain = workspace.Terrain
	local top = Vector3.new(128, 100, -128)
	local y = Vector3.yAxis
	local region = Region3.new(top - Vector3.new(32,16,32), top + Vector3.new(32,0,32))
	terrain:FillRegion(region, 4, Enum.Material.Grass)
	local cells = terrain:ReadVoxelChannels(region, 4, {"SolidMaterial", "SolidOccupancy"})
	assert(cells.SolidMaterial[1][1][1] == Enum.Material.Grass)
	assert(cells.SolidOccupancy[1][1][1] == 1)

	local function surface()
		local params = RaycastParams.new()
		params.FilterType = Enum.RaycastFilterType.Include
		params.FilterDescendantsInstances = {terrain}
		return workspace:Raycast(top + y * 16, -y * 64, params)
	end
	task.wait()
	local hit = assert(surface(), "Grass was not published")
	assert(hit.Instance == terrain and hit.Material == Enum.Material.Grass)
	assert(math.abs(hit.Position.Y - 102) < 0.01)

	local block = Instance.new("Part")
	block.Size = Vector3.one * 2
	block.Position = top + y * 14
	block.Parent = workspace
	task.wait(1.5)
	assert(math.abs(block.Position.Y - 103) < 0.15, "block missed the floor")
	assert(table.find(block:GetTouchingParts(), terrain), "ground contact missing")
	terrain:FillRegion(region, 4, Enum.Material.Air)
	task.wait(0.4)
	assert(not surface(), "ground still present")
	assert(block.Position.Y < 96, "block did not fall after removing its support")
	block:Destroy()
	print("Ground, contact and removal passed")
	print("@done")
end
