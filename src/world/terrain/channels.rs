//! Terrain channel tables. Source: https://create.roblox.com/docs/reference/engine/classes/Terrain#ReadVoxelChannels
//! and #WriteVoxelChannels. The server measurements here are from Studio 0.751.0.7511587, small synthetic regions.
//! An omitted channel retains its data. Validate the entire edit before committing the first cell.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Channel {
    Material,
    Index,
    Solid,
    Liquid,
}

impl Channel {
    fn name(self) -> &'static str {
        match self {
            Self::Material => "SolidMaterial",
            Self::Index => "SolidMaterialIndex",
            Self::Solid => "SolidOccupancy",
            Self::Liquid => "LiquidOccupancy",
        }
    }

    fn parse(lua: &Lua, value: LuaValue) -> Result<Self, Flow> {
        let Some(id) = lua.coerce_string(value)? else { return raise("Argument 3 must be array of channel ids") };
        for channel in [Self::Material, Self::Index, Self::Solid, Self::Liquid] {
            if id.as_bytes().as_ref() == channel.name().as_bytes() {
                return Ok(channel);
            }
        }
        raise(format!("Unknown channel id '{}'", id.to_string_lossy()))
    }
}

/// One voxel in the split view. Unlike ReadVoxels, ReadVoxelChannels divides both occupancy bytes by 255.
#[derive(Clone, Copy, Default)]
struct Data {
    material: u8,
    solid: u8,
    liquid: u8,
}

impl Data {
    fn channel(self, channel: Channel, items: &[LuaValue]) -> LuaValue {
        match channel {
            Channel::Material => items[usize::from(self.material)].clone(),
            Channel::Index => LuaValue::Integer(self.material.into()),
            Channel::Solid => LuaValue::Number(f64::from(self.solid) / 255.0),
            Channel::Liquid => LuaValue::Number(f64::from(self.liquid) / 255.0),
        }
    }

    fn write(&mut self, lua: &Lua, engine: &Engine, materials: &Materials, channel: Channel, value: LuaValue) -> Result<(), Flow> {
        if channel == Channel::Material {
            if let LuaValue::UserData(ud) = &value
                && let Ok(item) = ud.borrow::<crate::lua::types::LEnumItem>()
                && engine.reflection.enum_item_type_name(item.0) == "Material"
            {
                self.material = materials.cell(item.0);
                return Ok(());
            }
            return raise(format!("Enum.Material expected, got {}", crate::lua::typeof_value(engine, &value)));
        }
        let Some(number) = lua.coerce_number(value.clone())? else {
            return raise(format!("invalid argument #-1 to 'WriteVoxelChannels' (number expected, got {})", crate::lua::typeof_value(engine, &value)));
        };
        if channel == Channel::Index {
            let index = number.trunc();
            if !(0.0..=255.0).contains(&index) {
                return raise(format!("SolidMaterialIndex value {index} out of range [0, 255]"));
            }
            let slot = index as u8;
            if slot >= 64 {
                return raise("Out-of-bounds slot index can not be written");
            }
            // Only default slots exist in this store. Studio 0.751 returned 2..22 for Grass..Pavement.
            if usize::from(slot) >= MATERIALS.len() {
                return raise("Empty slot can not be written");
            }
            self.material = slot;
        } else {
            // Studio 0.751 writes 63, 127 and 191 for .25, .5 and .75. 1.1 wraps to 24.
            let byte = (number * 255.0) as i32 as u8;
            if channel == Channel::Solid {
                self.solid = byte;
            } else {
                self.liquid = byte;
            }
        }
        Ok(())
    }
}

impl Voxels {
    fn channels(&self, cell: IVec3) -> Data {
        let (key, at) = split(cell);
        let Some(chunk) = self.chunks.get(&key) else { return Data::default() };
        let value = chunk.cells[at];
        if value.material == WATER {
            Data { material: AIR, solid: 0, liquid: value.channel_byte() }
        } else {
            Data { material: value.material, solid: value.channel_byte(), liquid: chunk.mixed.as_ref().map_or(0, |bytes| bytes[at]) }
        }
    }
}

pub(super) fn read(lua: &Lua, engine: &Engine, materials: &Materials, args: &Args) -> Result<LuaMultiValue, Flow> {
    let (lo, count) = voxel_region(args)?;
    let LuaValue::Table(ids) = args.get(3) else { return raise("Argument 3 must be array of channel ids") };
    let mut channels = Vec::new();
    for i in 1..=ids.raw_len() {
        let id = Channel::parse(lua, ids.raw_get(i)?)?;
        if !channels.contains(&id) {
            channels.push(id);
        }
    }
    if channels.is_empty() {
        return raise("Argument 3 must be array of channel ids");
    }
    read_guard(count, channels.len())?;
    let items = if channels.contains(&Channel::Material) {
        materials.items.iter().map(|&item| crate::lua::enum_item_value(lua, engine, item)).collect::<LuaResult<Vec<_>>>()?
    } else {
        Vec::new()
    };
    let result = lua.create_table_with_capacity(0, channels.len() + 1)?;
    result.raw_set("Size", LuaValue::Vector(mlua::Vector::new(count.x as f32, count.y as f32, count.z as f32)))?;
    let voxels = &engine.state.borrow().terrain;
    for channel in channels {
        let table = lua.create_table_with_capacity(count.x as usize, 0)?;
        for x in 0..count.x {
            let plane = lua.create_table_with_capacity(count.y as usize, 0)?;
            for y in 0..count.y {
                let line = lua.create_table_with_capacity(count.z as usize, 0)?;
                for z in 0..count.z {
                    let data = voxels.channels(lo + IVec3::new(x, y, z));
                    line.raw_set(z + 1, data.channel(channel, &items))?;
                }
                plane.raw_set(y + 1, line)?;
            }
            table.raw_set(x + 1, plane)?;
        }
        result.raw_set(channel.name(), table)?;
    }
    Ok(values([LuaValue::Table(result)]))
}

fn array(value: LuaValue, count: i32, axis: char, x: i32, y: i32) -> Result<LuaTable, Flow> {
    match value {
        LuaValue::Table(table) if table.raw_len() == count as usize => Ok(table),
        _ => {
            let where_ = match axis {
                'Y' => format!(" at x={x}"),
                'Z' => format!(" at x={x}, y={y}"),
                _ => String::new(),
            };
            raise(format!("Array of size {count} expected for {axis} dimension{where_}"))
        }
    }
}

pub(super) fn write(lua: &Lua, engine: &Engine, materials: &Materials, args: &Args) -> Result<LuaMultiValue, Flow> {
    let (lo, count) = voxel_region(args)?;
    write_guard(lo, count)?;
    let LuaValue::Table(input) = args.get(3) else { return raise("No valid channel data provided") };
    let mut channels = Vec::new();
    for pair in input.pairs::<LuaValue, LuaValue>() {
        let (key, value) = pair?;
        channels.push((Channel::parse(lua, key)?, value));
    }
    if channels.is_empty() {
        return raise("No valid channel data provided");
    }
    let has = |channel| channels.iter().any(|(id, _)| *id == channel);
    if has(Channel::Material) && has(Channel::Index) {
        return raise("Cannot specify both SolidMaterial and SolidMaterialIndex in the same write");
    }
    let keep_solid = !has(Channel::Solid);
    let keep_liquid = !has(Channel::Liquid);
    let mut data = Vec::with_capacity(cell_total(count) as usize);
    {
        let voxels = &engine.state.borrow().terrain;
        for x in 0..count.x {
            for y in 0..count.y {
                for z in 0..count.z {
                    data.push(voxels.channels(lo + IVec3::new(x, y, z)));
                }
            }
        }
    }
    for (channel, value) in channels {
        let top = array(value, count.x, 'X', 0, 0)?;
        for x in 1..=count.x {
            let plane = array(top.raw_get(x)?, count.y, 'Y', x, 0)?;
            for y in 1..=count.y {
                let line = array(plane.raw_get(y)?, count.z, 'Z', x, y)?;
                for z in 1..=count.z {
                    let at = IVec3::new(x - 1, y - 1, z - 1);
                    data[index(at, count)].write(lua, engine, materials, channel, line.raw_get(z)?)?;
                }
            }
        }
    }
    let mut voxels = store(engine);
    for x in 0..count.x {
        for y in 0..count.y {
            for z in 0..count.z {
                let at = IVec3::new(x, y, z);
                let entry = data[index(at, count)];
                let mut solid = Cell::from_channel(entry.material, entry.solid);
                // 255/256 and full occupancy both read as 255 in the split view. Don't promote the former on an
                // unrelated channel write.
                if keep_solid && entry.solid == 255 && solid.material != AIR {
                    solid.occupancy = voxels.get(lo + at).occupancy;
                }
                if keep_liquid && entry.liquid == 255 && solid.material == AIR {
                    let old = voxels.get(lo + at);
                    if old.material == WATER {
                        solid = old;
                    }
                }
                voxels.set_channels(lo + at, solid, entry.liquid);
            }
        }
    }
    Ok(none())
}
