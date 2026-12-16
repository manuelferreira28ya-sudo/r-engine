//! Load Workspace terrain before the first script runs. Format reference (data layout only):
//! Rook, Copyright 2026 The Rook Contributors, Apache-2.0. See THIRD_PARTY_NOTICES.md.
//! https://github.com/AsyncFinn/rook/blob/81690e1c417c5c73b09e9330461990cf2bfc1985/docs/behavior/terrain/voxels.md
//! The storage below is r-engine's. A file chunk is split directly across at most eight
//! internal chunks, skipping air runs. No partly decoded grid is ever visible to scripts.

use glam::IVec3;
use rustc_hash::FxHashSet;
use std::sync::Arc;
use super::{AIR, WATER, MATERIALS, CHUNK, MOST_FILLED, Cell, Chunk, Voxels};
use crate::{Engine, UnemulatedMode, value::Value};

const SIDE: i32 = 32;
const VOLUME: usize = SIDE.pow(3) as usize;
const RATIO: i32 = SIDE / CHUNK;
const MAX_RECORDS: usize = MOST_FILLED as usize / VOLUME;
const _: () = assert!(SIDE == 2 * CHUNK);

pub(crate) fn mount(engine: &Engine) -> Result<(), String> {
    if !super::voxels_on() { return Ok(()); }
    let (Some(class), Some(key)) = (engine.reflection.class_id("Terrain"), engine.reflection.name_id("SmoothGrid")) else { return Ok(()) };
    let loaded = {
        let state = engine.state.borrow();
        let Some(id) = state.dom.find_child_of_class(engine.world().workspace, class) else { return Ok(()) };
        let Some(Value::String(bytes)) = state.dom.raw_get(id, key) else { return Ok(()) };
        if bytes.as_bytes().is_empty() { return Ok(()); }
        decode(bytes.as_bytes())
    };
    match loaded {
        Ok(mut data) => {
            let mut state = engine.state.borrow_mut();
            data.outbox = state.terrain.outbox.take();
            if let Some(outbox) = data.outbox.as_mut() {
                outbox.clear();
                // After a clear any changed chunk is sent in full.
                for &key in data.chunks.keys() { outbox.set(key, 0); }
            }
            data.cleared = true;
            data.revision = state.terrain.revision.saturating_add(1);
            state.terrain = data;
            drop(state);
            crate::world::terrain_surface::update(engine);
        }
        Err(reason) => {
            let message = format!("Terrain.SmoothGrid could not be loaded ({reason})");
            if engine.options.unemulated == UnemulatedMode::Error { return Err(message); }
            engine.missing_unprompted("Terrain", "SmoothGrid");
            engine.warn(message);
        }
    }
    Ok(())
}

fn decode(bytes: &[u8]) -> Result<Voxels, &'static str> {
    let mut grid = Voxels::default();
    let mut input = bytes.strip_prefix(&[1, 5]).ok_or("unsupported grid version or chunk size")?;
    let mut origin = IVec3::ZERO;
    let mut visited = FxHashSet::default();
    while !input.is_empty() {
        if visited.len() == MAX_RECORDS { return Err("grid exceeds the local chunk limit"); }
        let (header, body) = input.split_at_checked(12).ok_or("incomplete chunk position")?;
        input = body;
        // The four planes of the signed relative coordinate contain one byte for each axis.
        for axis in 0..3 {
            let increment = i32::from_be_bytes(std::array::from_fn(|plane| header[3 * plane + axis]));
            let coordinate = i64::from(origin[axis]) + i64::from(increment) * i64::from(RATIO);
            // Leave room for both neighbouring chunks and the surface's sampling border.
            if coordinate.abs() > i64::from(i32::MAX / CHUNK - 4) { return Err("chunk position out of range"); }
            origin[axis] = coordinate as i32;
        }
        if !visited.insert(origin) { return Err("repeated chunk position"); }
        input = read_record(input, origin, &mut grid)?;
    }
    Ok(grid)
}

fn read_record<'a>(mut input: &'a [u8], origin: IVec3, grid: &mut Voxels) -> Result<&'a [u8], &'static str> {
    let mut blocks: [Option<Chunk>; 8] = Default::default();
    let mut at = 0;
    while at < VOLUME {
        let mut next = || {
            let (&b, tail) = input.split_first().ok_or("incomplete voxel run")?;
            input = tail;
            Ok::<_, &'static str>(b)
        };
        let tag = next()?;
        let material = tag & 63;
        if usize::from(material) >= MATERIALS.len() { return Err("unsupported terrain material slot"); }
        let occupancy = if tag & 64 == 0 { 255 } else { next()? };
        let count = if tag & 128 == 0 { 1 } else { usize::from(next()?) + 1 };
        let shoreline = if tag & 128 != 0 && count == 1 { next()? } else { 0 };
        let end = at + count;
        if end > VOLUME { return Err("voxel run crosses a chunk boundary"); }
        if material != AIR {
            let water = if material != WATER && occupancy < 255 { shoreline } else { 0 };
            // X is contiguous in the file. The sparse grid keeps Z contiguous instead.
            for i in at..end {
                let i = i as i32;
                let local = IVec3::new(i % SIDE, i / (SIDE * SIDE), i / SIDE % SIDE);
                let (sub, slot) = super::split(local);
                let block = blocks[(sub.x * 4 + sub.y * 2 + sub.z) as usize].get_or_insert_with(Chunk::empty);
                block.cells[slot] = Cell { material, occupancy };
                block.filled += 1;
                if water != 0 {
                    block.mixed.get_or_insert_with(|| Box::new([0; super::CHUNK_CELLS]))[slot] = water;
                }
                block.wet += u32::from(material == WATER || water != 0);
            }
        }
        at = end;
    }
    for (i, block) in blocks.into_iter().enumerate() {
        let Some(block) = block else { continue };
        let i = i as i32;
        let key = origin + IVec3::new(i >> 2, i >> 1 & 1, i & 1);
        grid.filled += u64::from(block.filled);
        grid.wet += u64::from(block.wet);
        grid.changed_solids |= block.filled != block.wet || block.mixed.is_some();
        grid.edits.insert(key);
        grid.chunks.insert(key, Arc::new(block));
    }
    Ok(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start() -> Vec<u8> { [1u8, 5].into_iter().chain([0; 12]).collect() }

    fn fill(bytes: &mut Vec<u8>, material: u8, mut n: usize) {
        while n > 1 {
            let count = n.min(256);
            bytes.extend([128 | material, (count - 1) as u8]);
            n -= count;
        }
        if n == 1 { bytes.push(material); }
    }

    #[test]
    fn runs_span_internal_chunks_and_preserve_minimum_and_liquid_occupancy() {
        let mut bytes = start();
        bytes.extend([64 | 8, 0, 128 | 64 | 2, 63, 0, 191]);
        fill(&mut bytes, WATER, 31);
        fill(&mut bytes, AIR, VOLUME - 33);
        // Delta (-1, 0, 1). The next delta (1, -1, 0) is relative to that chunk.
        bytes.extend([255,0,0, 255,0,0, 255,0,0, 255,0,1]);
        fill(&mut bytes, AIR, VOLUME - 1);
        bytes.push(5);
        bytes.extend([0,255,0, 0,255,0, 0,255,0, 1,255,0]);
        bytes.push(9);
        fill(&mut bytes, AIR, VOLUME - 1);
        let grid = decode(&bytes).unwrap();
        assert_eq!(grid.count(), 35);
        assert_eq!(grid.get(IVec3::ZERO).read(), 1.0 / 256.0);
        assert_eq!(grid.get(IVec3::X).read(), 0.25);
        assert_eq!(grid.liquid(IVec3::X), 191);
        assert_eq!(grid.wet, 32);
        assert_eq!(grid.get(IVec3::Z).material, WATER);
        assert_eq!(grid.get(IVec3::X * 16).material, WATER);
        assert_eq!(grid.get(IVec3::new(-1, 31, 63)).material, 5);
        assert_eq!(grid.get(IVec3::new(0, -32, 32)).material, 9);
        assert_eq!(grid.get(IVec3::Y), Cell::EMPTY);
    }

    #[test]
    fn rejects_damaged_or_unsupported_cells_and_unbounded_coordinates() {
        assert!(decode(&[2, 5]).is_err());
        assert!(decode(&[1, 4]).is_err());
        assert!(decode(&[1, 5, 0, 0]).is_err());
        for truncated in [&[64 | 3][..], &[128 | 1], &[128 | 4, 0], &[23]] {
            let mut bytes = start();
            bytes.extend_from_slice(truncated);
            assert!(decode(&bytes).is_err());
        }
        let mut bytes = start();
        fill(&mut bytes, AIR, VOLUME);
        assert_eq!(decode(&bytes).unwrap().count(), 0);
        bytes[2] = 127;
        assert!(decode(&bytes).is_err());
        bytes[2] = 0;
        bytes.extend([0; 12]);
        fill(&mut bytes, AIR, VOLUME);
        assert!(decode(&bytes).is_err());
        let mut bytes = start();
        fill(&mut bytes, AIR, VOLUME - 1);
        bytes.extend([128 | 2, 1]);
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn a_saved_brick_slab_is_queryable_before_the_first_frame() {
        use rbx_dom_weak::{InstanceBuilder, WeakDom, types::Variant};
        let mut bytes = start();
        fill(&mut bytes, 5, 1024);
        fill(&mut bytes, AIR, VOLUME - 1024);
        let mut model = WeakDom::new(InstanceBuilder::new("DataModel"));
        let workspace = model.insert(model.root_ref(), InstanceBuilder::new("Workspace"));
        model.insert(workspace, InstanceBuilder::new("Terrain").with_property("SmoothGrid", Variant::BinaryString(bytes.into())));
        let mut place = Vec::new();
        rbx_binary::to_writer(&mut place, &model, &[workspace]).unwrap();
        let temp = std::env::temp_dir().join(format!("r-engine-test-grid-{}-{}.rbxl", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::write(&temp, place).unwrap();
        let spec = crate::mount::ProjectSpec { snapshots: vec![temp.to_string_lossy().replace('\\', "/")], ..Default::default() };
        let engine = Engine::new(crate::Options { mode: "play".into(), run_context: crate::RunContext::Server, local_player: false, ..Default::default() }).unwrap();
        let lua = mlua::Lua::new();
        let mounted = crate::mount::mount_project(&lua, &engine, &spec, std::time::Instant::now());
        std::fs::remove_file(temp).unwrap();
        mounted.unwrap();
        crate::world::tests::run(&lua, &engine, r#"
            local t = workspace.Terrain
            assert(t:CountCells() == 1024)
            local p = Vector3.new(12, 14, 12)
            local h = workspace:Raycast(p, -Vector3.yAxis * 20)
            assert(h and h.Instance == t and h.Material == Enum.Material.Brick and h.Position.Y == 4)
            t:Clear()
            task.wait()
            assert(t:CountCells() == 0 and not workspace:Raycast(p, -Vector3.yAxis * 20))
        "#);
    }
}
