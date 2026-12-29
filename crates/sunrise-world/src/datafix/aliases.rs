//! Retired registry IDs in current-version data, renamed through the schema that reads it.
//!
//! Everything that decodes saved or typed-in data calls this first, so no alias passes that boundary and the next save
//! writes the registered IDs.
use super::dynamic::{as_str, namespaced, string};
use super::schema::{Key, Ty, key, walk_from_parents};
use serde_json::Value;
use std::borrow::Cow;
use sunrise_core::nbt::{Compound, Tag};
use sunrise_core::registry_aliases::{AliasRegistry, any, any_in, target};

const SCHEMA: Key = key(super::CURRENT as u32, 9);

/// The entities whose `Item` is a stack that the schema leaves untyped.
const THROWN_ITEMS: [&str; 7] = [
    "minecraft:egg",
    "minecraft:ender_pearl",
    "minecraft:experience_bottle",
    "minecraft:eye_of_ender",
    "minecraft:fireball",
    "minecraft:small_fireball",
    "minecraft:snowball",
];

/// Rename every aliased ID under `data`, a value of type `root` in the current format.
pub fn rename(root: Ty, data: &mut Tag) {
    let mut each = |ty, rename: &mut dyn FnMut(&mut Tag)| {
        walk_from_parents(root, data, SCHEMA, ty, rename).expect("a rename cannot fail");
    };
    if any() {
        each(Ty::Entity, &mut |entity| {
            let id = as_str(entity.get("id")).unwrap_or_default();
            if THROWN_ITEMS.contains(&namespaced(&id).as_str())
                && let Some(item) = entity.get_mut("Item")
            {
                rename(Ty::ItemStack, item);
            }
        });
    }
    if any_in(AliasRegistry::BlockEntityType) {
        each(Ty::BlockEntity, &mut |entity| {
            if let Some(id) = entity.get_mut("id") {
                rename_id(AliasRegistry::BlockEntityType, id);
            }
        });
    }
    if any_in(AliasRegistry::Item) {
        each(Ty::ItemName, &mut |id| rename_id(AliasRegistry::Item, id));
        each(Ty::DataComponents, &mut |components| {
            if let Some(items) = components
                .get_mut("minecraft:repairable")
                .and_then(|repairable| repairable.get_mut("items"))
            {
                rename_ids(AliasRegistry::Item, items);
            }
        });
    }
    if any_in(AliasRegistry::Block) {
        each(Ty::BlockName, &mut |id| rename_id(AliasRegistry::Block, id));
        each(Ty::BlockState, &mut |state| match state {
            Tag::Compound(_) => {
                if let Some(id) = state.get_mut("id") {
                    rename_id(AliasRegistry::Block, id);
                }
            }
            _ => rename_id(AliasRegistry::Block, state),
        });
        each(Ty::FlatBlockState, &mut |state| {
            if let Some(text) = as_str(Some(state))
                && let (id, properties) = text.split_at(text.find('[').unwrap_or(text.len()))
                && let Some(to) = target(AliasRegistry::Block, id)
            {
                *state = string(&format!("{to}{properties}"));
            }
        });
        each(Ty::DataComponents, &mut rename_component_blocks);
    }
}

/// Rename every aliased ID in the data of an entity or block entity of type `kind`, whatever `id` it has.
pub fn rename_as(root: Ty, kind: &str, data: &mut Tag) {
    let Tag::Compound(fields) = data else { return };
    if !any() {
        return;
    }
    let mut written = fields.insert("id".into(), string(kind));
    if let (Ty::BlockEntity, Some(id)) = (root, &mut written) {
        rename_id(AliasRegistry::BlockEntityType, id);
    }
    rename(root, data);
    if let Tag::Compound(fields) = data {
        match written {
            Some(id) => fields.insert("id".into(), id),
            None => fields.remove_str("id"),
        };
    }
}

/// The components of an item stack, with every aliased ID renamed.
pub fn renamed_components(components: &Compound) -> Cow<'_, Compound> {
    renamed_compound(Ty::DataComponents, components)
}

/// `compound`, a value of type `root`, with every aliased ID renamed.
pub fn renamed_compound(root: Ty, compound: &Compound) -> Cow<'_, Compound> {
    if !any() {
        return Cow::Borrowed(compound);
    }
    let mut renamed = Tag::Compound(compound.clone());
    rename(root, &mut renamed);
    match renamed {
        Tag::Compound(renamed) => Cow::Owned(renamed),
        _ => unreachable!("renaming keeps a compound"),
    }
}

/// The value of the component `id`, with every aliased ID renamed.
pub fn renamed_component<'a>(id: &str, value: &'a Tag) -> Cow<'a, Tag> {
    if !any() {
        return Cow::Borrowed(value);
    }
    let mut components = Tag::compound([(id, value.clone())]);
    rename(Ty::DataComponents, &mut components);
    let renamed = components.get(id).cloned();
    Cow::Owned(renamed.expect("renaming keeps every component"))
}

/// Rename every aliased ID in the JSON of a data-driven registry entry: item and block holder sets, and block states.
pub fn rename_definition(definition: &mut Value) {
    fn ids(registry: AliasRegistry, value: &mut Value) {
        match value {
            Value::String(id) => {
                if let Some(to) = target(registry, id) {
                    *id = to.to_owned();
                }
            }
            Value::Array(members) => members.iter_mut().for_each(|member| ids(registry, member)),
            Value::Object(set) => {
                for (field, value) in set {
                    match field.as_str() {
                        "value" | "values" | "base" | "subtract" => ids(registry, value),
                        _ => walk(field, value),
                    }
                }
            }
            _ => {}
        }
    }
    /// A block state object; a string is one only where the field can't name a state provider.
    fn states(value: &mut Value, provider: bool) {
        match value {
            Value::String(_) if !provider => ids(AliasRegistry::Block, value),
            Value::Array(states_in) => states_in
                .iter_mut()
                .for_each(|state| states(state, provider)),
            Value::Object(state) => {
                if !state.contains_key("type")
                    && let Some(id) = state.get_mut("id")
                {
                    ids(AliasRegistry::Block, id);
                }
                fields(state);
            }
            _ => {}
        }
    }
    fn walk(field: &str, value: &mut Value) {
        match field {
            "items" | "supported_items" | "primary_items" => ids(AliasRegistry::Item, value),
            "blocks" | "immune_blocks" => ids(AliasRegistry::Block, value),
            "states" | "default_state" | "low_states" | "high_states" | "data" => {
                states(value, false);
            }
            "block_state" | "block_state_provider" | "source" | "then" | "fallback" => {
                states(value, true);
            }
            "minecraft:custom_data" => {}
            _ => match value {
                Value::Object(object) => fields(object),
                Value::Array(values) => values.iter_mut().for_each(|value| walk("", value)),
                _ => {}
            },
        }
    }
    fn fields(object: &mut serde_json::Map<String, Value>) {
        let simple = object
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|kind| kind.trim_start_matches("minecraft:") == "simple");
        for (field, value) in object {
            match field.as_str() {
                "state" => states(value, !simple),
                field => walk(field, value),
            }
        }
    }
    if any() {
        walk("", definition);
    }
}

/// A saved block entity with every aliased ID renamed. `items_path` leads to the stack list of a mod's block entity,
/// which no schema types.
pub fn renamed_block_entity<'a>(entity: &'a Tag, items_path: &[String]) -> Cow<'a, Tag> {
    if !any() {
        return Cow::Borrowed(entity);
    }
    let mut renamed = entity.clone();
    rename(Ty::BlockEntity, &mut renamed);
    let list = items_path
        .iter()
        .try_fold(&mut renamed, |at, key| at.get_mut(key));
    if let Some(Tag::List(stacks)) = list {
        for stack in stacks {
            rename(Ty::ItemStack, stack);
        }
    }
    Cow::Owned(renamed)
}

/// `minecraft:tool` rules and the per-block keys of `minecraft:debug_stick_state`.
fn rename_component_blocks(components: &mut Tag) {
    if let Some(Tag::List(rules)) = components
        .get_mut("minecraft:tool")
        .and_then(|tool| tool.get_mut("rules"))
    {
        for blocks in rules.iter_mut().filter_map(|rule| rule.get_mut("blocks")) {
            rename_ids(AliasRegistry::Block, blocks);
        }
    }
    if let Some(Tag::Compound(states)) = components.get_mut("minecraft:debug_stick_state") {
        *states = std::mem::take(states)
            .into_iter()
            .map(|(block, property)| {
                let to = target(AliasRegistry::Block, &block.to_string_lossy());
                (to.map_or(block, Into::into), property)
            })
            .collect();
    }
}

/// A holder set: one ID, a `#tag` or a list of IDs.
fn rename_ids(registry: AliasRegistry, ids: &mut Tag) {
    match ids {
        Tag::List(ids) => ids.iter_mut().for_each(|id| rename_id(registry, id)),
        id => rename_id(registry, id),
    }
}

fn rename_id(registry: AliasRegistry, id: &mut Tag) {
    if let Some(to) = as_str(Some(id)).and_then(|id| target(registry, &id)) {
        *id = string(to);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sunrise_core::nbt::parse_snbt;
    use sunrise_core::registry_aliases::scope;

    fn tag(snbt: &str) -> Tag {
        parse_snbt(snbt).unwrap().0
    }

    fn aliased() -> impl Drop {
        scope(&[
            (AliasRegistry::Block, "demo:old_stone", "minecraft:stone"),
            (AliasRegistry::Item, "demo:old_stick", "minecraft:stick"),
            (AliasRegistry::Item, "demo:old_box", "minecraft:shulker_box"),
            (
                AliasRegistry::BlockEntityType,
                "demo:old_chest",
                "minecraft:chest",
            ),
        ])
    }

    #[test]
    fn stacks_rename_every_nested_id_and_keep_the_rest() {
        let _aliases = aliased();
        let mut stack = tag(r##"{id:"demo:old_box",count:2,components:{
            "minecraft:container":[{slot:3,item:{id:"demo:old_stick",count:5}}],
            "minecraft:bundle_contents":[{id:"demo:old_stick"}],
            "minecraft:block_entity_data":{id:"demo:old_chest",Items:[{Slot:1b,id:"demo:old_stick",count:1}]},
            "minecraft:can_break":{blocks:["demo:old_stone","#demo:tag"]},
            "minecraft:tool":{rules:[{blocks:"demo:old_stone",speed:2.0f}]},
            "minecraft:repairable":{items:"demo:old_stick"},
            "minecraft:debug_stick_state":{"demo:old_stone":"axis"},
            "minecraft:custom_data":{id:"demo:old_stick"}}}"##);
        rename(Ty::ItemStack, &mut stack);
        assert_eq!(
            stack,
            tag(r##"{id:"minecraft:shulker_box",count:2,components:{
            "minecraft:container":[{slot:3,item:{id:"minecraft:stick",count:5}}],
            "minecraft:bundle_contents":[{id:"minecraft:stick"}],
            "minecraft:block_entity_data":{id:"minecraft:chest",Items:[{Slot:1b,id:"minecraft:stick",count:1}]},
            "minecraft:can_break":{blocks:["minecraft:stone","#demo:tag"]},
            "minecraft:tool":{rules:[{blocks:"minecraft:stone",speed:2.0f}]},
            "minecraft:repairable":{items:"minecraft:stick"},
            "minecraft:debug_stick_state":{"minecraft:stone":"axis"},
            "minecraft:custom_data":{id:"demo:old_stick"}}}"##)
        );
    }

    #[test]
    fn block_entities_rename_their_type_before_its_fields_are_read() {
        let _aliases = aliased();
        let saved = tag(
            r#"{id:"demo:old_chest",x:1,y:2,z:3,Items:[{Slot:0b,id:"demo:old_stick",count:4}],lock:{a:1}}"#,
        );
        assert_eq!(
            *renamed_block_entity(&saved, &[]),
            tag(
                r#"{id:"minecraft:chest",x:1,y:2,z:3,Items:[{Slot:0b,id:"minecraft:stick",count:4}],lock:{a:1}}"#
            )
        );
        let nested = tag(
            r#"{id:"demo:machine",inv:{Stacks:[{Slot:0b,id:"demo:old_stick",count:4}]},Items:"text"}"#,
        );
        assert_eq!(
            *renamed_block_entity(&nested, &["inv".into(), "Stacks".into()]),
            tag(
                r#"{id:"demo:machine",inv:{Stacks:[{Slot:0b,id:"minecraft:stick",count:4}]},Items:"text"}"#
            )
        );
    }

    #[test]
    fn thrown_entities_rename_the_stack_they_show() {
        let _aliases = aliased();
        let ridden = |id: &str, item: &str| {
            tag(&format!(
                r#"{{id:"minecraft:pig",Passengers:[{{id:"{id}",Item:{{id:"{item}",count:1}}}}]}}"#
            ))
        };
        for id in THROWN_ITEMS.into_iter().chain(["snowball"]) {
            let mut tree = ridden(id, "demo:old_stick");
            rename(Ty::EntityTree, &mut tree);
            assert_eq!(tree, ridden(id, "minecraft:stick"));
        }
        let mut data = tag(r#"{Item:{id:"demo:old_stick",count:1}}"#);
        rename_as(Ty::EntityTree, "minecraft:snowball", &mut data);
        assert_eq!(data, tag(r#"{Item:{id:"minecraft:stick",count:1}}"#));
        let mut data = tag(r#"{id:"demo:old_chest",RecordItem:{id:"demo:old_stick"}}"#);
        rename_as(Ty::BlockEntity, "minecraft:jukebox", &mut data);
        let renamed = r#"{id:"minecraft:chest",RecordItem:{id:"minecraft:stick"}}"#;
        assert_eq!(data, tag(renamed));
    }

    #[test]
    fn registry_definitions_rename_holder_sets_and_block_states_only() {
        use serde_json::json;
        let _aliases = aliased();
        let definition = |stone: &str, stick: &str| {
            json!({
                "supported_items": stick,
                "primary_items": {"type": "neoforge:or", "values": [stick, "#demo:tag"]},
                "attribute_modifiers": [{"id": "demo:old_stone"}],
                "effects": {"minecraft:hit_block": [{
                    "requirements": {"predicate": {"items": [stick], "components": {
                        "minecraft:custom_data": {"items": "demo:old_stick"}}}},
                    "effect": {"block_state": {"id": stone}, "immune_blocks": stone}}]},
                "block_state_provider": {"type": "minecraft:rule_based", "rules": [
                    {"if_true": {"type": "minecraft:matching_blocks", "blocks": [stone]},
                     "then": {"type": "minecraft:copy_properties", "source": {"id": stone}}},
                    {"then": "demo:old_stone"},
                    {"then": {"type": "minecraft:rotated", "state": "demo:old_stone"}},
                    {"then": {"type": "minecraft:simple", "state": stone}},
                    {"then": {"type": "minecraft:weighted", "entries": [{"data": stone, "weight": 1}]}}]}
            })
        };
        let mut value = definition("demo:old_stone", "demo:old_stick");
        rename_definition(&mut value);
        assert_eq!(value, definition("minecraft:stone", "minecraft:stick"));
    }

    #[test]
    fn block_states_rename_the_block_and_keep_its_properties() {
        let _aliases = aliased();
        let mut piston = tag(
            r#"{id:"minecraft:piston",blockState:{id:"demo:old_stone",properties:{axis:"x"}}}"#,
        );
        rename(Ty::BlockEntity, &mut piston);
        assert_eq!(
            piston,
            tag(
                r#"{id:"minecraft:piston",blockState:{id:"minecraft:stone",properties:{axis:"x"}}}"#
            )
        );
        let mut jigsaw = tag(r#"{id:"minecraft:jigsaw",final_state:"demo:old_stone[axis=x]"}"#);
        rename(Ty::BlockEntity, &mut jigsaw);
        assert_eq!(
            jigsaw,
            tag(r#"{id:"minecraft:jigsaw",final_state:"minecraft:stone[axis=x]"}"#)
        );
    }
}
