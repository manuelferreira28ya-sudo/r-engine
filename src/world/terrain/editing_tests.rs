//! Synthetic Play server probes, Studio 0.751.0.7511587. No pre-existing terrain or place assets.
use super::*;
use super::super::tests::{run, start};

#[test]
fn narrow_reads_budget_the_nested_tables_before_allocating_them() {
    // Test the budget directly so a regression cannot allocate the rejected arrays in CI.
    assert!(read_guard(IVec3::new(1 << 22, 1, 1), 2).is_err());
    assert!(read_guard(IVec3::new(512, 512, 1), 4).is_err());
    assert!(read_guard(IVec3::new(512, 512, 1), 2).is_ok());
    assert!(read_guard(IVec3::new(1, 1, 1 << 22), 4).is_ok());
    assert!(read_guard(IVec3::splat(161), 4).is_ok());
}

#[test]
fn clear_and_replace_keep_occupancy_and_respect_the_region() {
    let (lua, engine) = start();
    run(&lua, &engine, r##"
        local T, V, M = workspace.Terrain, Vector3.new, Enum.Material
        local box = Region3.new(V(-4, 0, 0), V(4, 4, 4))
        local left = Region3.new(V(-4, 0, 0), V(0, 4, 4))
        T:WriteVoxels(box, 4, { {{M.Rock}}, {{M.Rock}} }, { {{.25}}, {{.75}} })
        local function check(material, amount)
            local m, o = T:ReadVoxels(box, 4)
            assert(m[1][1][1] == material and o[1][1][1] == amount, m[1][1][1].Name)
            assert(m[2][1][1] == M.Rock and o[2][1][1] == .75)
        end
        T:ReplaceMaterial(left, 4, M.Rock, M.Ice)
        check(M.Ice, .25)
        T:ReplaceMaterial(left, 4, M.Rock, M.Snow)
        check(M.Ice, .25)
        T:ReplaceMaterial(left, 4, M.Ice, M.Water)
        check(M.Water, .25)
        T:ReplaceMaterial(left, 4, M.Water, M.Snow)
        check(M.Snow, .25)
        T:ReplaceMaterial(left, 4, M.Snow, M.Air)
        check(M.Air, 0)
        T:ReplaceMaterial(left, 4, M.Air, M.Rock)
        check(M.Rock, 1)
        T:ReplaceMaterial(left, 4, M.Rock, M.Plastic)
        check(M.Grass, 1)
        local ok, err = pcall(T.ReplaceMaterial, T, box, 2, M.Grass, M.Rock)
        assert(not ok and err == "Resolution has to be 4")
        check(M.Grass, 1)
        local color = T:GetMaterialColor(M.Grass)
        T:Clear()
        assert(T:CountCells() == 0 and T:GetMaterialColor(M.Grass) == color)
        local m, o = T:ReadVoxels(box, 4)
        assert(m[1][1][1] == M.Air and o[2][1][1] == 0)
    "##);
}

#[test]
fn cylinder_rolls_with_its_frame_and_includes_centres_on_the_caps() {
    let (lua, engine) = start();
    run(&lua, &engine, r##"
        local T, V, M = workspace.Terrain, Vector3.new, Enum.Material
        local p = V(-64, 128, 64)
        local box = Region3.new(p - Vector3.one * 12, p + Vector3.one * 12)
        local function check(frame, height, radius, count, sum)
            T:Clear()
            T:FillCylinder(frame, height, radius, M.Rock)
            local m, o = T:ReadVoxels(box, 4)
            local n, total = 0, 0
            for x = 1, 6 do for y = 1, 6 do for z = 1, 6 do
                if m[x][y][z] == M.Rock then
                    n += 1
                    total += o[x][y][z] * 256
                end
            end end end
            assert(n == count and total == sum, `{n} {total}`)
            return o
        end
        local cf = CFrame.new(p)
        local o = check(cf, 6, 9, 32, 5048)
        assert(o[4][4][4] == 1 and o[5][4][4] == 171/256 and o[5][4][5] == 33/256)
        o = check(cf * CFrame.Angles(0, 0, math.pi / 2), 6, 9, 32, 5048)
        assert(o[5][4][4] == 0 and o[4][5][4] == 171/256 and o[4][5][5] == 33/256)
        check(cf, 12, 4, 16, 1200)
        check(CFrame.new(p + V(2, 2, 2)), 2, 3, 1, 192)
        check(CFrame.new(p + V(2, 2, 2)), 2, .1, 1, 7)
        check(CFrame.new(p + V(2, 2, 2)), 2, 1.3, 1, 83)
        check(cf, 3, 4, 0, 0)
        for _, dimensions in {{0, 4}, {4, 0}, {-1, 4}} do
            local ok, err = pcall(T.FillCylinder, T, cf, dimensions[1], dimensions[2], M.Rock)
            assert(not ok and err == "Extents cannot be empty", err)
        end
        assert(not pcall(T.FillCylinder, T, cf, 1e20, 1e20, M.Rock))
        assert(T:CountCells() == 0)
    "##);
}

#[test]
fn channel_tables_keep_separate_liquid_and_solid_occupancies() {
    let (lua, engine) = start();
    run(&lua, &engine, r##"
        local T, M = workspace.Terrain, Enum.Material
        local box = Region3.new(Vector3.zero, Vector3.one * 4)
        local function write(material, solid, liquid)
            local function row(x) return x and {{{x}}} end
            T:WriteVoxelChannels(box, 4, {SolidMaterial = row(material), SolidOccupancy = row(solid), LiquidOccupancy = row(liquid)})
        end
        local function check(material, amount, solid, liquid, slot)
            local m, o = T:ReadVoxels(box, 4)
            assert(m[1][1][1] == material and o[1][1][1] * 256 == amount, `{m[1][1][1]} {o[1][1][1] * 256}`)
            local d = T:ReadVoxelChannels(box, 4, {"SolidMaterial", "SolidMaterialIndex", "SolidOccupancy", "LiquidOccupancy"})
            assert(d.Size == Vector3.one and d.SolidMaterial.Size == nil)
            assert(d.SolidOccupancy[1][1][1] == solid / 255 and d.LiquidOccupancy[1][1][1] == liquid / 255)
            assert(d.SolidMaterial[1][1][1] == (if material == M.Water then M.Air else material))
            assert(d.SolidMaterialIndex[1][1][1] == slot)
        end
        write(M.Rock, nil, nil)
        write(nil, .5, nil)
        check(M.Air, 0, 0, 0, 0)
        write(M.Rock, .25, .75)
        check(M.Rock, 63, 63, 191, 8)
        write(nil, .5, nil)
        check(M.Rock, 127, 127, 191, 8)
        write(nil, nil, .5)
        check(M.Rock, 127, 127, 127, 8)
        write(nil, 1, nil)
        check(M.Rock, 256, 255, 0, 8)
        write(M.Air, .75, .5)
        check(M.Water, 127, 0, 127, 0)
        write(M.Water, 1, 1)
        check(M.Water, 256, 0, 255, 0)
        write(M.Plastic, .25, 0)
        check(M.Grass, 63, 63, 0, 2)
        write(M.Rock, .333, .333)
        check(M.Rock, 84, 84, 84, 8)
        write(nil, 0, nil)
        check(M.Water, 84, 0, 84, 0)
        T:WriteVoxelChannels(box, 4, {SolidMaterialIndex = {{{8}}}, SolidOccupancy = {{{.004}}}})
        check(M.Rock, 1, 1, 84, 8)
        T:WriteVoxels(box, 4, {{{M.Rock}}}, {{{.25}}})
        check(M.Rock, 64, 64, 0, 8)
        T:FillBlock(CFrame.new(2, 2, 2), Vector3.one * 4, M.Water)
        check(M.Rock, 64, 64, 255, 8)
        T:FillRegion(box, 4, M.Water)
        check(M.Water, 256, 0, 255, 0)
        T:Clear()
        T:WriteVoxels(box, 4, {{{M.Snow}}}, {{{.25}}})
        T:WriteVoxelChannels(box, 4, {SolidMaterialIndex = {{{1}}}})
        check(M.Water, 64, 0, 64, 0)
        T:Clear()
        for _, pair in {{.001, 1}, {.004, 1}, {.333, 85}, {.5, 128}, {.5019, 128}, {.75, 192}, {.99, 253}, {.995, 255}, {.9961, 255}, {.9999, 256}} do
            T:WriteVoxels(box, 4, {{{M.Rock}}}, {{{pair[1]}}})
            check(M.Rock, pair[2], math.min(255, pair[2]), 0, 8)
        end
        for _, pair in {{.5019, 127}, {.99, 252}, {.995, 253}, {.9961, 254}, {.9999, 254}, {1, 256}, {1.1, 24}} do
            write(M.Rock, pair[1], 0)
            check(M.Rock, pair[2], math.min(255, pair[2]), 0, 8)
        end
        local d = T:ReadVoxelChannels(box, 4, {"SolidMaterial", "SolidMaterial"})
        assert(d.SolidOccupancy == nil and d.SolidMaterial[1][1][1] == M.Rock)
        T:Clear()
        check(M.Air, 0, 0, 0, 0)
    "##);
}

#[test]
fn malformed_channels_fail_before_writing_any_cell() {
    let (lua, engine) = start();
    run(&lua, &engine, r##"
        local T, V, M = workspace.Terrain, Vector3.new, Enum.Material
        local box = Region3.new(Vector3.zero, V(8, 8, 8))
        local bad = {{{M.Rock, M.Rock}, {M.Rock, M.Rock}}, {{M.Rock, M.Rock}, {M.Rock, 1}}}
        local function fails(message, method, ...)
            local ok, err = pcall(method, T, ...)
            assert(not ok and err == message, tostring(err))
            assert(T:CountCells() == 0)
        end
        fails("Resolution has to be 4", T.ReadVoxelChannels, box, 2, {"SolidMaterial"})
        fails("Region is too large", T.WriteVoxelChannels, Region3.new(Vector3.zero, Vector3.one * 648), 4, {})
        fails("Argument 3 must be array of channel ids", T.ReadVoxelChannels, box, 4, {})
        fails("Unknown channel id 'Bogus'", T.ReadVoxelChannels, box, 4, {"Bogus"})
        fails("No valid channel data provided", T.WriteVoxelChannels, box, 4, {})
        fails("Unknown channel id 'Size'", T.WriteVoxelChannels, box, 4, {Size = V(2, 2, 2)})
        fails("Array of size 2 expected for X dimension", T.WriteVoxelChannels, box, 4, {SolidOccupancy = {}})
        fails("Array of size 2 expected for Y dimension at x=1", T.WriteVoxelChannels, box, 4, {SolidOccupancy = {{}, {}}})
        fails("Array of size 2 expected for Z dimension at x=1, y=1", T.WriteVoxelChannels, box, 4, {LiquidOccupancy = {{{}, {}}, {}}})
        fails("Enum.Material expected, got number", T.WriteVoxelChannels, box, 4, {SolidMaterial = bad})
        local one = Region3.new(Vector3.zero, Vector3.one * 4)
        fails("Cannot specify both SolidMaterial and SolidMaterialIndex in the same write", T.WriteVoxelChannels, one, 4,
            {SolidMaterial = {{{M.Rock}}}, SolidMaterialIndex = {{{8}}}})
        fails("Empty slot can not be written", T.WriteVoxelChannels, one, 4, {SolidMaterialIndex = {{{23}}}})
        fails("Out-of-bounds slot index can not be written", T.WriteVoxelChannels, one, 4, {SolidMaterialIndex = {{{64}}}})
        fails("SolidMaterialIndex value -1 out of range [0, 255]", T.WriteVoxelChannels, one, 4, {SolidMaterialIndex = {{{-1}}}})
        local valid = {{{1, 1}, {1, 1}}, {{1, 1}, {1, 1}}}
        T:WriteVoxelChannels(box, 4, {LiquidOccupancy = valid})
        assert(T:CountCells() == 8)
        bad[2][2][2] = M.Rock
        valid[2][2][2] = "bad"
        assert(not pcall(T.WriteVoxelChannels, T, box, 4, {SolidMaterial = bad, SolidOccupancy = valid}))
        local m, o = T:ReadVoxels(box, 4)
        for x = 1, 2 do for y = 1, 2 do for z = 1, 2 do
            assert(m[x][y][z] == M.Water and o[x][y][z] == 1)
        end end end
    "##);
    assert_eq!(engine.state.borrow().terrain.revision(), 8);
}

#[test]
fn edits_invalidate_surfaces_and_clear_releases_chunks() {
    let mut voxels = Voxels::default();
    let at = IVec3::new(-1, 0, -17);
    let rock = Cell { material: 8, occupancy: 62 };
    voxels.set(at, rock);
    let revision = voxels.revision();
    assert!(revision > 0);
    voxels.set_channels(at, rock, 191);
    assert!(voxels.revision() > revision);
    assert_eq!((voxels.get(at), voxels.liquid(at), voxels.count()), (rock, 191, 1));
    let revision = voxels.revision();
    voxels.replace(at, IVec3::ONE, 8, 18);
    assert_eq!((material_enum(voxels.get(at).material), voxels.liquid(at)), ("Ice", 191));
    assert!(voxels.revision() > revision);
    voxels.replace(at, IVec3::ONE, WATER, AIR);
    assert_eq!((material_enum(voxels.get(at).material), voxels.liquid(at)), ("Ice", 0));
    voxels.set_channels(at, rock, 191);
    voxels.replace(at, IVec3::ONE, 8, AIR);
    assert_eq!(voxels.count(), 0);
    voxels.set_channels(at, rock, 191);
    voxels.fill_cells(at, IVec3::ONE, WATER);
    assert_eq!((voxels.get(at).material, voxels.liquid(at)), (WATER, 255));
    let revision = voxels.revision();
    voxels.clear();
    assert!(voxels.chunks.is_empty() && voxels.count() == 0 && voxels.revision() > revision);
}

#[test]
fn narrow_fills_cannot_allocate_millions_of_chunks() {
    assert!(write_guard(IVec3::ZERO, IVec3::new(1, MOST_FILLED as i32, 1)).is_err());
    assert!(write_guard(IVec3::new(-1, -1, -1), IVec3::new(1024, 64, 1024)).is_ok());
    assert!(write_guard(IVec3::splat(i32::MIN), IVec3::ZERO).is_ok());
}

#[test]
fn pending_edits_cover_removed_chunks_and_reset_on_clear() {
    let mut voxels = Voxels::default();
    let at = IVec3::new(-1, -17, 16);
    let key = IVec3::new(-1, -2, 1);
    let rock = Cell { material: 8, occupancy: 62 };
    voxels.set(at, rock);
    voxels.set(at - IVec3::X, rock);
    assert!(voxels.has_chunk(key));
    let (cleared, dirty) = voxels.take_edits();
    assert!(!cleared && dirty.len() == 1 && dirty.contains(&key));
    voxels.set(at, rock);
    assert!(voxels.take_edits().1.is_empty());
    voxels.set_channels(at, rock, 191);
    assert!(voxels.take_edits().1.contains(&key));
    voxels.set(at - IVec3::X, Cell::EMPTY);
    voxels.take_edits();
    voxels.set(at, Cell::EMPTY);
    assert!(!voxels.has_chunk(key) && voxels.take_edits().1.contains(&key));
    voxels.set(at, rock);
    voxels.clear();
    voxels.set(IVec3::ZERO, rock);
    let (cleared, dirty) = voxels.take_edits();
    assert!(cleared && dirty.len() == 1 && dirty.contains(&IVec3::ZERO));
    let (cleared, dirty) = voxels.take_edits();
    assert!(!cleared && dirty.is_empty());
}
