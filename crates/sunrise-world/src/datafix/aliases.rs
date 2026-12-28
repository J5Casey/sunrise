//! Retired registry IDs in current-version data, renamed through the schema that reads it.
//!
//! Everything that decodes saved or typed-in data calls this first, so no alias passes that boundary and the next save
//! writes the registered IDs.
use super::dynamic::{as_str, string};
use super::schema::{Key, Ty, key, walk_from_parents};
use std::borrow::Cow;
use sunrise_core::nbt::{Compound, Tag};
use sunrise_core::registry_aliases::{AliasRegistry, any, any_in, target};

const SCHEMA: Key = key(super::CURRENT as u32, 9);

/// Rename every aliased ID under `data`, a value of type `root` in the current format.
pub fn rename(root: Ty, data: &mut Tag) {
    let mut each = |ty, rename: &mut dyn FnMut(&mut Tag)| {
        walk_from_parents(root, data, SCHEMA, ty, rename).expect("a rename cannot fail");
    };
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

/// The components of an item stack, with every aliased ID renamed.
pub fn renamed_components(components: &Compound) -> Cow<'_, Compound> {
    if !any() {
        return Cow::Borrowed(components);
    }
    let mut renamed = Tag::Compound(components.clone());
    rename(Ty::DataComponents, &mut renamed);
    match renamed {
        Tag::Compound(renamed) => Cow::Owned(renamed),
        _ => unreachable!("renaming keeps a compound"),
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
