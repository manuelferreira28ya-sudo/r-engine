//! CopyRegion snapshots the occupied chunks intersecting a pair of inclusive cell
//! coordinates. Edits use copy-on-write. A copy of Terrain.MaxExtents on a sparse world
//! costs space proportional to the occupied chunks, including after Terrain:Clear().
//! https://create.roblox.com/docs/reference/engine/classes/Terrain#CopyRegion
//! https://create.roblox.com/docs/reference/engine/classes/TerrainRegion#SizeInCells

use super::{AIR, CHUNK, MOST_CHUNKS, Chunk, Voxels, split};
use crate::{
    Engine, InstanceId, State, instance,
    lua::{Flow, instance_id, instance_value, none, raise, values}, services::MethodFn, value::Value,
};
use glam::IVec3;
use lune_roblox::datatypes::types as lune;
use mlua::prelude::*;
use rbx_dom_weak::types as dom;
use rustc_hash::{FxHashMap, FxHashSet};
use std::{rc::Rc, sync::Arc};

#[derive(Default)]
pub(crate) struct Regions(FxHashMap<InstanceId, Rc<Region>>);

struct Region {
    lo: IVec3,
    hi: IVec3,
    chunks: Vec<(IVec3, Arc<Chunk>)>,
}

impl Region {
    fn take(voxels: &Voxels, lo: IVec3, hi: IVec3) -> Result<Self, Flow> {
        if lo.cmpgt(hi).any() { return raise("The region can not be empty or inverted."); }
        let (first, last) = (split(lo).0, split(hi).0);
        let mut chunks = Vec::new();
        let mut add = |key, chunk: &Arc<Chunk>| {
            if chunks.len() >= MOST_CHUNKS as usize { return raise("Region is too large"); }
            chunks.push((key, chunk.clone()));
            Ok(())
        };
        let span = (last - first + IVec3::ONE).as_i64vec3();
        if span.x * span.y * span.z < voxels.chunks.len() as i64 {
            for x in first.x..=last.x {
                for y in first.y..=last.y {
                    for z in first.z..=last.z {
                        let key = IVec3::new(x, y, z);
                        if let Some(chunk) = voxels.chunks.get(&key) { add(key, chunk)?; }
                    }
                }
            }
        } else {
            for (&key, chunk) in &voxels.chunks {
                if key.cmpge(first).all() && key.cmple(last).all() { add(key, chunk)?; }
            }
        }
        Ok(Self { lo, hi, chunks })
    }

    fn paste(&self, voxels: &mut Voxels, corner: IVec3, erase: bool) -> Result<(), Flow> {
        let shift = corner - self.lo;
        // A translation by a fractional chunk can turn one stored chunk into eight.
        // Check the allocation bound before erasing any destination cells.
        if self.chunks.len() > MOST_CHUNKS as usize / 8 {
            let mut keys = FxHashSet::default();
            for (key, _) in &self.chunks {
                let base = *key * CHUNK;
                let first = split(base.max(self.lo) + shift).0;
                let last = split((base + CHUNK - 1).min(self.hi) + shift).0;
                for x in first.x..=last.x {
                    for y in first.y..=last.y {
                        for z in first.z..=last.z {
                            keys.insert(IVec3::new(x, y, z));
                            if keys.len() > MOST_CHUNKS as usize { return raise("Region is too large"); }
                        }
                    }
                }
            }
        }
        if erase { voxels.fill_cells(corner, self.hi - self.lo + IVec3::ONE, AIR); }
        for (key, chunk) in &self.chunks {
            let origin = *key * CHUNK;
            let lo = origin.max(self.lo);
            let hi = (origin + CHUNK - 1).min(self.hi);
            for x in lo.x..=hi.x {
                for y in lo.y..=hi.y {
                    for z in lo.z..=hi.z {
                        let p = IVec3::new(x, y, z);
                        let at = split(p).1;
                        let cell = chunk.cells[at];
                        if cell.material != AIR {
                            let water = chunk.mixed.as_ref().map_or(0, |bytes| bytes[at]);
                            voxels.set_channels(p + shift, cell, water);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

fn position(p: dom::Vector3int16) -> IVec3 { IVec3::new(p.x.into(), p.y.into(), p.z.into()) }

fn region(value: &LuaValue) -> Option<(IVec3, IVec3)> {
    let LuaValue::UserData(ud) = value else { return None };
    let r = dom::Region3int16::from(*ud.borrow::<lune::Region3int16>().ok()?);
    Some((position(r.min), position(r.max)))
}

fn corner(value: &LuaValue) -> Option<IVec3> {
    let LuaValue::UserData(ud) = value else { return None };
    Some(position(dom::Vector3int16::from(*ud.borrow::<lune::Vector3int16>().ok()?)))
}

pub(crate) fn cloned(state: &mut State, map: &[(InstanceId, InstanceId)]) {
    let regions = &mut state.terrain_regions.0;
    if regions.is_empty() { return; }
    for &(source, target) in map {
        if let Some(snapshot) = regions.get(&source).cloned() { regions.insert(target, snapshot); }
    }
}

pub(super) fn methods(engine: &Rc<Engine>) -> [(&'static str, MethodFn); 2] {
    let class = engine.reflection.class_id("TerrainRegion").expect("TerrainRegion in reflection");
    let size = engine.reflection.name_id("SizeInCells").expect("SizeInCells in reflection");
    engine.hooks.borrow_mut().instance_freed.push(Box::new(|state, id| {
        if !state.terrain_regions.0.is_empty() { state.terrain_regions.0.remove(&id); }
    }));
    [
        ("CopyRegion", Rc::new(move |lua, engine, _, args| {
            let (lo, hi) = super::typed(engine, args, 1, "Region3int16", region)?;
            let id = {
                let mut state = engine.state.borrow_mut();
                let snapshot = Region::take(&state.terrain, lo, hi)?;
                let id = instance::create_named(&mut state, &engine.reflection, class, "TerrainRegion");
                let dims = (hi - lo + IVec3::ONE).as_vec3();
                let size_value = Value::Vector3(dom::Vector3::new(dims.x, dims.y, dims.z));
                instance::raw_set_silent(&mut state, &engine.reflection, id, size, size_value);
                state.terrain_regions.0.insert(id, Rc::new(snapshot));
                id
            };
            Ok(values([instance_value(lua, engine, id)?]))
        })),
        ("PasteRegion", Rc::new(move |_, engine, _, args| {
            let erase = match args.get(3) {
                LuaValue::Boolean(v) => *v,
                LuaValue::Number(v) => *v != 0.0,
                LuaValue::Integer(v) => *v != 0,
                LuaValue::String(text) => text.as_bytes().eq_ignore_ascii_case(b"true"),
                _ => false,
            };
            let at = super::typed(engine, args, 2, "Vector3int16", corner)?;
            let Some(id) = instance_id(args.get(1)) else { return raise("TerrainRegion expected"); };
            let mut state = engine.state.borrow_mut();
            if state.dom.get(id).is_none_or(|v| v.class != class) { return raise("TerrainRegion expected"); }
            if let Some(region) = state.terrain_regions.0.get(&id).cloned() {
                region.paste(&mut state.terrain, at, erase)?;
            } else {
                // A new TerrainRegion is one empty cell. Do not silently erase the destination
                // for a saved region whose serialized extents have not been decoded.
                let saved = engine.reflection.name_id("SmoothGrid").and_then(|name| state.dom.raw_get(id, name));
                if matches!(saved, Some(Value::String(bytes)) if !bytes.as_bytes().is_empty()) {
                    return raise("Pasting a serialized TerrainRegion is not supported");
                }
                if erase { state.terrain.set(at, super::Cell::EMPTY); }
            }
            Ok(none())
        })),
    ]
}

#[cfg(test)]
mod tests {
    use crate::{Engine, Options, RunContext};

    fn check(source: &str) {
        let engine = Engine::new(Options { mode: "play".into(), run_context: RunContext::Server, local_player: false,
            unemulated: crate::UnemulatedMode::Error, ..Options::default() }).unwrap();
        let lua = mlua::Lua::new();
        crate::lua::start(&lua, &engine).unwrap();
        crate::world::tests::run(&lua, &engine, source);
    }

    #[test]
    fn copy_region_freezes_solid_and_liquid_across_the_origin() {
        check(r##"
            local t=workspace.Terrain
            local v,i=Vector3.new,Vector3int16.new
            local function cell(x)
                return Region3.new(v(x*4,0,0),v((x+1)*4,4,4))
            end
            local function read(x)
                local data=t:ReadVoxelChannels(cell(x),4,{"SolidMaterial","SolidOccupancy","LiquidOccupancy"})
                return data.SolidMaterial[1][1][1], data.SolidOccupancy[1][1][1], data.LiquidOccupancy[1][1][1]
            end
            t:WriteVoxelChannels(cell(-1),4,{
                SolidMaterial={{{Enum.Material.Rock}}},SolidOccupancy={{{.25}}},LiquidOccupancy={{{.75}}}
            })
            t:FillRegion(cell(1),4,Enum.Material.Water)
            local snapshot=t:CopyRegion(Region3int16.new(i(-1,0,0),i(1,0,0)))
            assert(snapshot:IsA("TerrainRegion") and snapshot.IsSmooth and not snapshot.Parent)
            assert(snapshot.SizeInCells==v(3,1,1),tostring(snapshot.SizeInCells))
            local clone=snapshot:Clone()
            snapshot:Destroy()
            t:Clear()
            for x=15,19 do t:FillRegion(cell(x),4,Enum.Material.Ice) end
            t:PasteRegion(clone,i(16,0,0),false)
            local m,s,w=read(16)
            assert(m==Enum.Material.Rock and s==63/255 and w==191/255)
            local _,_,liquid=read(18)
            assert(liquid==1 and read(17)==Enum.Material.Ice)
            t:PasteRegion(clone,i(16,0,0),true)
            assert(read(17)==Enum.Material.Air and read(15)==Enum.Material.Ice and read(19)==Enum.Material.Ice)
            assert(t:CountCells()==4)
            t:Clear()
            t:PasteRegion(clone,i(-1,0,0),true)
            assert(t:CountCells()==2 and read(-1)==Enum.Material.Rock)
        "##);
    }

    #[test]
    fn copy_region_allows_sparse_world_snapshots_and_overlapping_pastes() {
        check(r##"
            local t=workspace.Terrain
            local v,i=Vector3.new,Vector3int16.new
            local function stripe(x,material)
                t:FillBlock(CFrame.new(4*x+2,2,2), v(4,4,4), material)
            end
            local function at(x)
                local l=v(4*x,0,0)
                return t:ReadVoxels(Region3.new(l,l+Vector3.one*4),4)[1][1][1]
            end
            stripe(-1,Enum.Material.Grass)
            stripe(0,Enum.Material.Sand)
            stripe(1,Enum.Material.Brick)
            local all=t:CopyRegion(t.MaxExtents)
            local small=t:CopyRegion(Region3int16.new(i(-1,0,0),i(1,0,0)))
            t:PasteRegion(small,i(0,0,0),true)
            assert(at(0)==Enum.Material.Grass and at(1)==Enum.Material.Sand and at(2)==Enum.Material.Brick)
            t:Clear()
            stripe(1500,Enum.Material.Ice)
            t:PasteRegion(all,t.MaxExtents.Min,true)
            assert(t:CountCells()==3)
            assert(at(-1)==Enum.Material.Grass and at(0)==Enum.Material.Sand and at(1)==Enum.Material.Brick)
            assert(at(2)==Enum.Material.Air and at(1500)==Enum.Material.Air)
            local one=t:CopyRegion(Region3int16.new(i(1,0,0),i(1,0,0)))
            assert(one.SizeInCells==Vector3.one)
            local invalid=Region3int16.new(i(1,0,0),i(-1,0,0))
            assert(not pcall(t.CopyRegion,t,invalid))
            assert(not pcall(t.PasteRegion,t,workspace,i(0,0,0),true))
            assert(not pcall(t.PasteRegion,t,one,Vector3.zero,true))
            assert(not pcall(t.PasteRegion,t,one,i(0,0,0),{}))
            assert(t:CountCells()==3)
        "##);
    }

    #[test]
    fn copied_ground_rejoins_the_surface_at_the_next_step() {
        check(r##"
            local t=workspace.Terrain
            local v,i=Vector3.new,Vector3int16.new
            t:FillBlock(CFrame.new(0,-8,0),v(48,16,48),Enum.Material.Brick)
            local a=t:CopyRegion(Region3int16.new(i(-6,-4,-6),i(5,-1,5)))
            t:Clear()
            t:PasteRegion(a,i(19,1,4),false)
            task.wait()
            local hit=workspace:Raycast(v(100,50,40),v(0,-60,0))
            assert(hit and hit.Instance==t and hit.Material==Enum.Material.Brick and hit.Position.Y==20)
            assert(not workspace:Raycast(v(0,50,0),v(0,-60,0)))
            a:Destroy()
        "##);
    }
}
