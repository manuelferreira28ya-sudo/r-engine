//! BodyPartDescription children and the matching HumanoidDescription fields. Studio 0.747.0.7471481, server and client,
//! tools/parity/probes/humanoid_descriptions.luau (2026-12-13): applying six colours adds six children with the description,
//! the next blank description removes all six, and one colour adds one. Roblox's Upgraded HumanoidDescription API
//! (https://devforum.roblox.com/t/3105706) describes the two-way mapping, including edits and removal of children.
//! The child stores the metadata only. Loading body assets remains outside the offline avatar builder.

use super::{ClassId, EnumItemId, Hooks, InstanceId, NameId, Rc, Reflection, State, Value, core, dom};
use crate::services::Behaviors;

#[derive(Clone, Copy)]
struct Fields {
    description: ClassId,
    child: ClassId,
    kind: NameId,
    colour: NameId,
    asset: NameId,
}

#[derive(Clone, Copy)]
struct Part {
    kind: EnumItemId,
    colour: NameId,
    asset: NameId,
}

impl Fields {
    fn new(r: &Reflection) -> Option<Self> {
        Some(Self {
            description: r.class_id("HumanoidDescription")?,
            child: r.class_id("BodyPartDescription")?,
            kind: r.name_id("BodyPart")?,
            colour: r.name_id("Color")?,
            asset: r.name_id("AssetId")?,
        })
    }

    // Roblox documents one child per part. For duplicates use the first matching child, in GetChildren order.
    fn find(self, state: &State, parent: InstanceId, kind: EnumItemId) -> Option<InstanceId> {
        state.dom.at(parent).children.iter().copied().find(|&id| {
            state.dom.at(id).class == self.child && state.dom.raw_get(id, self.kind).and_then(Value::as_enum) == Some(kind)
        })
    }

    fn update_parent(self, state: &mut State, r: &Reflection, hooks: &Hooks, parent: InstanceId, kind: EnumItemId) {
        if !state.dom.get(parent).is_some_and(|object| object.class == self.description) { return; }
        let Some(part) = part_fields(r, kind) else { return };
        let item = self.find(state, parent, kind);
        let colour = item.and_then(|id| state.dom.raw_get(id, self.colour)).cloned().unwrap_or(Value::Color3(dom::Color3::new(0.0, 0.0, 0.0)));
        let asset = item.and_then(|id| state.dom.raw_get(id, self.asset)).cloned().unwrap_or(Value::Number(0.0));
        core::raw_set(state, r, hooks, parent, part.colour, colour);
        core::raw_set(state, r, hooks, parent, part.asset, asset);
    }
}

fn part_fields(r: &Reflection, kind: EnumItemId) -> Option<Part> {
    let name = &r.enum_item_info(kind).name;
    Some(Part { kind, colour: r.name_id(&format!("{name}Color"))?, asset: r.name_id(name)? })
}

pub(crate) fn install_description_colours(behaviors: &mut Behaviors, reflection: &Reflection) {
    let Some(fields) = Fields::new(reflection) else { return };
    for limb in ["Head", "Torso", "LeftArm", "RightArm", "LeftLeg", "RightLeg"] {
        let Some(part) = reflection.enum_item("BodyPart", limb).and_then(|kind| part_fields(reflection, kind)) else { continue };
        for (field, property) in [(part.colour, fields.colour), (part.asset, fields.asset)] {
            let Some(info) = reflection.class_property(fields.description, field).cloned() else { continue };
            behaviors.add_setter(fields.description, field, Rc::new(move |lua, engine, parent, value| {
                let r = &engine.reflection;
                let value = crate::lua::convert::coerce(lua, engine, &info, &value)?;
                let hooks = engine.hooks.borrow();
                let mut state = engine.state.borrow_mut();
                if !core::raw_set(&mut state, r, &hooks, parent, field, value.clone()) { return Ok(()); }
                if let Some(child) = fields.find(&state, parent, part.kind) {
                    core::raw_set(&mut state, r, &hooks, child, property, value);
                } else {
                    let child = core::create_named(&mut state, r, fields.child, "BodyPartDescription");
                    core::raw_set_silent(&mut state, r, child, fields.kind, Value::EnumItem(part.kind));
                    for (from, to) in [(part.colour, fields.colour), (part.asset, fields.asset)] {
                        if let Some(value) = state.dom.raw_get(parent, from).cloned() {
                            core::raw_set_silent(&mut state, r, child, to, value);
                        }
                    }
                    core::set_parent(&mut state, r, &hooks, child, Some(parent))?;
                }
                Ok(())
            }));
        }
    }
    for property in [fields.kind, fields.colour, fields.asset] {
        let Some(info) = reflection.class_property(fields.child, property).cloned() else { continue };
        behaviors.add_setter(fields.child, property, Rc::new(move |lua, engine, child, value| {
            let r = &engine.reflection;
            let value = crate::lua::convert::coerce(lua, engine, &info, &value)?;
            let hooks = engine.hooks.borrow();
            let mut state = engine.state.borrow_mut();
            let old = state.dom.raw_get(child, fields.kind).and_then(Value::as_enum);
            if core::raw_set(&mut state, r, &hooks, child, property, value)
                && let Some(parent) = state.dom.at(child).parent
            {
                let new = state.dom.raw_get(child, fields.kind).and_then(Value::as_enum);
                if let Some(kind) = old.filter(|_| old != new) {
                    fields.update_parent(&mut state, r, &hooks, parent, kind);
                }
                if let Some(kind) = new {
                    fields.update_parent(&mut state, r, &hooks, parent, kind);
                }
            }
            Ok(())
        }));
    }
}

pub(super) fn moved(state: &mut State, r: &Reflection, hooks: &Hooks, id: InstanceId, parents: [Option<InstanceId>; 2]) {
    let Some(fields) = Fields::new(r) else { return };
    let Some(kind) = state.dom.raw_get(id, fields.kind).and_then(Value::as_enum) else { return };
    for parent in parents.into_iter().flatten() {
        fields.update_parent(state, r, hooks, parent, kind);
    }
}
