//! `/clone` loads the source block entity's data and components into the placed block's own.
use crate::game::commands::R;
use sunrise_command::CommandError;
use sunrise_core::nbt::Tag;
use sunrise_game_data::text::Text;
use sunrise_gameplay_common::{game::GameGameExt1 as _, hoppers::HopperState};
use sunrise_world::{level::flags, registry::BlockStateId};

/// What `/clone` takes from a block entity.
pub(in crate::game::server_side) struct CloneData {
    tag: Tag,
    /// Sunrise's own, which no block entity data shows.
    stack_limit: Option<u32>,
    /// A hopper's `TransferCooldown`, which `tag` holds for the vanilla block only.
    hopper_cooldown: Option<i32>,
}

impl crate::game::ServerGame<'_> {
    pub(in crate::game::server_side) fn clone_data(
        &self,
        lp: &crate::game::server_side::ServerTurn,
        pos: [i32; 3],
    ) -> Option<CloneData> {
        let key = (pos[0], pos[1], pos[2]);
        Some(CloneData {
            tag: self.block_entity_nbt(lp, pos)?,
            stack_limit: lp.common.lv.world.container_stack_limit(key),
            hopper_cooldown: (self.is_hopper(lp, pos)).then(|| self.hopper_cooldown(lp, key)),
        })
    }
    fn is_hopper(&self, lp: &crate::game::server_side::ServerTurn, pos: [i32; 3]) -> bool {
        let name = self.common.data_block_name(&lp.common, pos);
        sunrise_game_data::block_entity_types::factory_block(&name) == "minecraft:hopper"
    }
    /// The block entity `CloneCommands`' barrier takes away first: whether there was one.
    pub(in crate::game::server_side) fn clear_clone_destination(
        &mut self,
        lp: &mut crate::game::server_side::ServerTurn,
        pos: [i32; 3],
    ) -> bool {
        let key = (pos[0], pos[1], pos[2]);
        if !lp.common.lv.world.block_entities.contains_key(&key) {
            return false;
        }
        self.drop_block_entity(lp, pos);
        lp.common.lv.world.invalidate_replaced_group(key);
        true
    }
    /// Gives the block now at `pos` its own block entity where it has none.
    pub(in crate::game::server_side) fn ensure_clone_entity(
        &mut self,
        lp: &mut crate::game::server_side::ServerTurn,
        pos: [i32; 3],
    ) {
        let key = (pos[0], pos[1], pos[2]);
        if !lp.common.lv.world.block_entities.contains_key(&key) {
            let landed = lp.common.lv.world.block(pos[0], pos[1], pos[2]);
            if let Some(own) = self.new_block_entity_for_state(lp, landed) {
                lp.common.lv.world.replace_block_entity(key, own);
            }
        }
    }
    /// `loadCustomOnly`, then `setComponents`, on the block entity of the block now at `pos`.
    pub(in crate::game::server_side) fn load_clone_data(
        &mut self,
        lp: &mut crate::game::server_side::ServerTurn,
        pos: [i32; 3],
        data: CloneData,
    ) {
        let key = (pos[0], pos[1], pos[2]);
        let CloneData {
            tag,
            stack_limit,
            hopper_cooldown,
        } = data;
        self.load_block_entity_tag(lp, pos, tag);
        if let Some(cooldown) = hopper_cooldown
            && self.is_hopper(lp, pos)
        {
            (lp.lv.hoppers).insert(key, HopperState::with_cooldown(cooldown));
        }
        let world = &mut lp.common.lv.world;
        if let Some(limit) = stack_limit
            && world.block_entities.contains_key(&key)
        {
            world.set_container_stack_limit(key, limit);
        }
    }
    /// The second `setBlock` of a block copied with a block entity: a block `onPlace` turned into another is replaced, and drops what it holds.
    pub(in crate::game::server_side) fn write_cloned_state_again(
        &mut self,
        lp: &mut crate::game::server_side::ServerTurn,
        pos: [i32; 3],
        state: BlockStateId,
        strict: bool,
    ) -> R<()> {
        let skipped = if strict {
            flags::UPDATE_SKIP_ALL_SIDEEFFECTS
        } else {
            0
        };
        self.set_block_live(lp, pos, state, flags::UPDATE_CLIENTS | skipped, true);
        self.server_process_level_events(lp)
            .map_err(|e| CommandError::new(Text::literal(e.to_string())))
    }
}

use sunrise_gameplay_common::game::native_hooks::SharedGameExt1 as _;
