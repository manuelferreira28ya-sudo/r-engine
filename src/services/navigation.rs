//! Gamepad navigation is a choice per UserInputService, independent of which controllers are connected.
//! Studio 0.750.0.7502041, Windows Play, client and server: all eight slots enabled with no gamepads,
//! disabled slots omitted in order, and writes for Keyboard and Touch ignored. See docs/engine.md.

use std::{cell::Cell, rc::Rc};

use mlua::prelude::*;

use super::{Behaviors, ClassId, Reflection, bool_param, enum_item_value, enum_param, method, none, string_value, values};

pub(super) fn install(behaviors: &mut Behaviors, reflection: &Reflection, input: ClassId) {
    let slots = ["Gamepad1", "Gamepad2", "Gamepad3", "Gamepad4", "Gamepad5", "Gamepad6", "Gamepad7", "Gamepad8"]
        .map(|name| reflection.enum_item("UserInputType", name));
    let enabled = Rc::new(Cell::new(u8::MAX));
    if let Some(n) = reflection.name_id("GetNavigationGamepads") {
        let enabled = enabled.clone();
        behaviors.add_method(input, n, method(move |lua, engine, _, _| {
            let pads = lua.create_table_with_capacity(enabled.get().count_ones() as usize, 0)?;
            for (index, item) in slots.into_iter().enumerate() {
                if enabled.get() & (1 << index) != 0 && let Some(item) = item {
                    pads.raw_push(enum_item_value(lua, engine, item)?)?;
                }
            }
            Ok(values([LuaValue::Table(pads)]))
        }));
    }
    if let Some(n) = reflection.name_id("IsNavigationGamepad") {
        let enabled = enabled.clone();
        behaviors.add_method(input, n, method(move |lua, engine, _, args| {
            let item = enum_param(lua, engine, args.get(1), 1, "UserInputType")?;
            let active = slots.iter().position(|&slot| slot == Some(item)).is_some_and(|index| enabled.get() & (1 << index) != 0);
            Ok(values([LuaValue::Boolean(active)]))
        }));
    }
    if let Some(n) = reflection.name_id("SetNavigationGamepad") {
        behaviors.add_method(input, n, method(move |lua, engine, _, args| {
            // The common signature check already rejected strings other than true or false.
            let on = match args.get(2) {
                LuaValue::String(text) => text.as_bytes().eq_ignore_ascii_case(b"true"),
                value => bool_param(engine, value, 2)?,
            };
            let item = enum_param(lua, engine, args.get(1), 1, "UserInputType")?;
            if let Some(index) = slots.iter().position(|&slot| slot == Some(item)) {
                let bit = 1u8 << index;
                enabled.set(if on { enabled.get() | bit } else { enabled.get() & !bit });
            }
            Ok(none())
        }));
    }
    if let Some(n) = reflection.name_id("GetStringForKeyCode") {
        behaviors.add_method(input, n, method(|lua, engine, _, args| {
            let abbreviated = !args.get(2).is_nil()
                && Some(enum_param(lua, engine, args.get(2), 2, "KeyCodeStringFormat")?) == engine.reflection.enum_item("KeyCodeStringFormat", "Abbreviated");
            let item = enum_param(lua, engine, args.get(1), 1, "KeyCode")?;
            let name = &*engine.reflection.enum_item_info(item).name;
            let text = if abbreviated { abbreviation(name) } else { None }.unwrap_or_else(|| {
                if engine.options.server() || engine.options.edit_mode() {
                    name
                } else {
                    key_label(name, engine.profile().localization.system_locale_id())
                }
            });
            Ok(values([string_value(lua, text)?]))
        }));
    }
}

fn abbreviation(key: &str) -> Option<&'static str> {
    Some(match key {
        "Backspace" => "Bksp", "Return" => "Enter", "Escape" => "Esc", "Delete" => "Del", "Insert" => "Ins",
        "PageUp" => "PgUp", "PageDown" => "PgDn", "CapsLock" => "Caps",
        "RightShift" => "RShift", "LeftShift" => "LShift", "RightControl" => "RCtrl", "LeftControl" => "LCtrl",
        "RightAlt" => "RAlt", "LeftAlt" => "LAlt", "RightMeta" => "RMeta", "LeftMeta" => "LMeta",
        "MouseLeftButton" => "LMB", "MouseMiddleButton" => "MMB", "MouseRightButton" => "RMB",
        _ => return None,
    })
}

// A playing client returns the unshifted key on its keyboard and empty text for an unprintable key.
// No OS keyboard is consulted. Use the profile's system locale as an approximation for the keyboard:
// a Portuguese (Portugal) layout measured in Play, otherwise US QWERTY.
fn key_label<'a>(name: &'a str, locale: &str) -> &'a str {
    if name.len() == 1 || name.starts_with("Button") || name.starts_with("DPad") || name.starts_with("Thumbstick") {
        return name;
    }
    let pt = locale.eq_ignore_ascii_case("pt-pt") || locale.eq_ignore_ascii_case("pt_pt");
    match name {
        "Space" => " ",
        "Zero" | "RightParenthesis" => "0", "One" | "Exclamation" => "1", "Two" | "At" => "2",
        "Three" | "Hash" => "3", "Four" | "Dollar" => "4", "Five" | "Percent" => "5",
        "Six" | "Caret" => "6", "Seven" | "Ampersand" => "7", "Eight" | "Asterisk" => "8",
        "Nine" | "LeftParenthesis" => "9", "Period" | "GreaterThan" => ".", "Comma" | "LessThan" => ",",
        "KeypadPlus" => "+", "KeypadMinus" => "-", "Print" => "*",
        "Minus" | "Underscore" => if pt { "'" } else { "-" },
        "Equals" | "Plus" => if pt { "«" } else { "=" },
        "BackSlash" | "Pipe" => if pt { "~" } else { "\\" },
        "Quote" | "QuotedDouble" => if pt { "º" } else { "'" },
        "Slash" | "Question" => if pt { "-" } else { "/" },
        "Semicolon" | "Colon" => if pt { "Ç" } else { ";" },
        "LeftBracket" | "LeftCurly" => if pt { "+" } else { "[" },
        "RightBracket" | "RightCurly" => if pt { "´" } else { "]" },
        "Backquote" | "Tilde" => if pt { "\\" } else { "\x60" },
        _ => "",
    }
}
