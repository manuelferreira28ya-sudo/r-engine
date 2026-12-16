# Terrain in a headless playtest

The [ground example](../examples/terrain.luau) builds its own floor, reads the cells, drops a block onto it, then removes the floor and checks that the block falls. Run from the repository root in an empty session.

```sh
r-engine run --run-context server --offline --physics on --harness examples/terrain.luau --seconds 3
```

Look for `Ground, contact and removal passed` and a successful run. Casts work with physics off too. To test falling, contacts, floor material or buoyancy, enable physics.

## Saved places

The loader reads the Workspace's `SmoothGrid` from binary and XML place snapshots and from a Terrain instance mounted by Rojo. It builds the initial surface before scripts run. A saved floor can be raycast on the first frame. Subsequent script edits use the same grid.

The [format reference](https://github.com/AsyncFinn/rook/blob/81690e1c417c5c73b09e9330461990cf2bfc1985/docs/behavior/terrain/voxels.md) describes version 1 with 32 cells per side in a stored chunk. The reader validates the complete stream before installing it. A damaged stream, an unsupported version or a material outside the standard slots produces a warning and a missing-feature entry. With `--unemulated error` it fails the mount. The limit is 2,048 stored chunks per place. The older block grid, custom slots and exporting an edited grid into a new place file are outside this reader.

To copy ground at runtime, use [`CopyRegion`](https://create.roblox.com/docs/reference/engine/classes/Terrain#CopyRegion) and [`PasteRegion`](https://create.roblox.com/docs/reference/engine/classes/Terrain#PasteRegion). Their coordinates count cells and both corners are included. A region owns its snapshot even when the source changes or overlaps the destination. The last argument of `PasteRegion` determines whether air in the copy erases existing cells.

```luau
local terrain = workspace.Terrain
local low = Vector3int16.new(-8, -4, -8)
local high = Vector3int16.new(7, -1, 7)
local floor = terrain:CopyRegion(Region3int16.new(low, high))
assert(floor.SizeInCells == Vector3.new(16, 4, 16))
terrain:PasteRegion(floor, Vector3int16.new(24, -4, -8), true)
floor:Destroy()
```

A copy of `Terrain.MaxExtents` on a sparse map shares the occupied chunks until a write. A copy is local to the session. A `TerrainRegion` serialized separately in a file has no equivalent snapshot in this implementation.

## When a change becomes visible

A call such as `FillBlock` updates cell reads immediately. Wait for simulation before testing the result with a ray or a moving part. An old surface can still be hit in the same callback that cleared it. A cast from inside a solid ignores its exit face. The surface belongs to `workspace.Terrain`. The material of a hit comes from the particular cell.

Server edits reach loopback clients with the other changes of the frame. A joining client gets the current grid and can cast against the initial surface before its first simulation step. A ReplicatedFirst script cannot hit the terrain until its Workspace children arrive. Each later delivery describes the cells that changed. In a Studio 0.750.0.7502041 server and client Play test, the server filled a Grass region and the client painted it Sand. The server still read Grass. A server edit of one cell to Ice left its neighbour Sand on the client. A server clear removed a separate client-only cell too. The emulator has no terrain streaming. It coalesces writes in a frame and can differ from Studio when a server rewrites unchanged data over a local override.

## Reading and writing

The [Terrain API](https://create.roblox.com/docs/reference/engine/classes/Terrain) uses four-stud cells. For a predictable region use `region:ExpandToGrid(4)`. Read the returned three-dimensional arrays in X, Y, Z order, beginning at 1. The channel result has one top-level `Size`.

- `FillBlock`, `FillBall`, `FillWedge`, `FillCylinder` and `FillRegion` edit the same grid. `Clear` empties it. `ReplaceMaterial` changes the matching cells in the region and preserves occupancy for a change between nonempty materials.
- `ReadVoxels` gives one material and one occupancy per cell. `ReadVoxelChannels` can distinguish water in a partly solid cell. It accepts `SolidMaterial`, `SolidMaterialIndex`, `SolidOccupancy` and `LiquidOccupancy`.
- `WriteVoxels` and `WriteVoxelChannels` check the arrays before changing the grid. Omitted channels retain their values when compatible with the new contents. A full solid displaces water. The standard material indices run from 2 for Grass to 22 for Pavement. Custom slots are outside this implementation.

The two views use different quantization. In Studio 0.751.0.7511587 server Play a Rock occupancy of 0.25 written by `WriteVoxels` read back as 64/256, with a solid channel of 64/255. Writing channels for Rock at 0.25 with water at 0.75 gave Rock at 63/256, a solid channel of 63/255 and a liquid channel of 191/255. A cylinder centred at a grid intersection, height 6 and radius 9, occupied 32 cells with a total of 5048 units of 1/256. Rolling it 90 degrees about Z preserved both totals.

## Surface and simulation

The surface approximation averages the crossings between adjacent cell centres. It merges flat faces in each chunk and rebuilds edited chunks and their neighbours. Terrain and the parts rigidly welded to it share a fixed assembly. Editing a cell wakes nearby bodies. Distant sleepers keep their contacts. The engine creates no visible helper parts. A downward ray from 16 studs above the nominal top of a 64 by 16 by 64 Grass block travelled 14 studs in Studio. A sphere of radius 2 travelled 12. On Brick the distances were 16 and 14. A two-stud cube settled with its centre about 3 studs above the Grass block's nominal top. An R6 root stood about 5 studs above it and the Humanoid reported Grass.

`GetTouchingParts()` on a part crossing the solid surface can return Terrain. A ball tangent from above counted in Studio 0.750, a block flush from above did not, and a 0.001 stud overlap counted for both. Parts deep inside the solid did not report a surface contact. Bounds and parts-in-part queries leave Terrain out. Passing Terrain as the query part raises an error. Raycast filters can include or exclude Terrain, and `IgnoreWater` skips liquid.

Water can trigger touch events and does not appear in `GetTouchingParts()`. A submerged part in contact with the bottom has one touch with Terrain. The engine integrates drag for the whole assembly, including its rotation. The water force model uses submerged volume, assembly mass, gravity and drag by projected area. In Studio 0.750, a fully immersed two-stud cube at density 0.7 rose at about 10.33 studs/s under gravity 196.2 and 4.21 under gravity 80. A non-colliding part fell freely. Rotation, the waterline on a curved object, welded assemblies and shores use approximations.

## Limits

- Ordinary walking paths can cross flat, rectangular solid faces and continue onto aligned parts. The planner checks at most 8,192 nearby panels. Wait for simulation after changing the cells. Sloped routes, swimming and jumps are outside the horizontal planner. A path through a carved cave can differ from Studio's navigation mesh.
- Voxel surfaces approximate Studio's fine geometry. Material-specific noise, sharp changes at seams, edge normals and the contact point of a swept shape can differ. The solver uses contact shapes fitted to the visible surface. It does not resolve an object buried deep inside the solid. `CountCells` counts occupied cells, which can differ from Studio near a fractional edge.
- There is no rendered water or terrain. Wave motion and the complete Humanoid swimming controller are outside this model.
- A read or array write is limited to 4,194,304 cells. A read may allocate up to 1,048,576 nested tables across its returned channels. Split a very flat region into smaller reads if it reaches this limit. A fill is bounded to 67,108,864 cells and a single allocation to 32,768 chunks. The chunk side is 16 cells. The surface limit is 131,072 panels. If geometry exceeds it, the engine discards the surface and reports a missing feature. Clear the grid and retry with a smaller or less fragmented scene. These allocation and panel limits protect the local process.
- `R_ENGINE_TERRAIN_VOXELS=0` disables the voxel store for diagnosis. Leave it unset for normal runs.

See [the engine contract](engine.md) for phase ordering, the collision solver and the remaining compatibility limits.
