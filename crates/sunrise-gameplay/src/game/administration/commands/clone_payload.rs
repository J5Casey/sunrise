//! `CloneCommands.clone` between reading the source and copying its block ticks: the order of
//! its writes, and the source block entity's data and components in the placed block's own.
use crate::game::commands::{R, err};
use std::collections::VecDeque;
use sunrise_command::CommandError;
use sunrise_core::{nbt::Tag, position::BlockPos};
use sunrise_game_data::text::Text;
use sunrise_gameplay_common::game::native_hooks::SharedGameExt1 as _;
use sunrise_gameplay_common::{game::GameGameExt1 as _, hoppers::HopperState};
use sunrise_level::world::World;
use sunrise_world::{level::flags, registry::BlockStateId};

/// `CloneBlockInfo`: a block to copy, and the state it replaces.
struct CloneBlock {
    to: [i32; 3],
    state: BlockStateId,
    data: Option<CloneData>,
    /// `previousStateAtDestination`, from before the command's first write.
    previous: BlockStateId,
}

/// The blocks of one `/clone`, in the three lists that go in one after the other: what a block
/// of a later list hangs on is in before it, and what an earlier block's `onPlace` does to a
/// later cell is done before that cell's block is in.
#[derive(Default)]
pub(in crate::game::server_side) struct CloneBlocks {
    /// No block entity, and a solid render or a full collision shape.
    solid: Vec<CloneBlock>,
    with_entity: Vec<CloneBlock>,
    other: Vec<CloneBlock>,
    /// The source cells in the order a move clears them: the last of `other` first.
    clear: VecDeque<[i32; 3]>,
}

impl CloneBlocks {
    /// Every block, in placement order.
    fn iter(&self) -> impl DoubleEndedIterator<Item = &CloneBlock> {
        (self.solid.iter())
            .chain(&self.with_entity)
            .chain(&self.other)
    }
    /// What the destination holds now, for the notices of the end.
    pub(in crate::game::server_side) fn read_destination(&mut self, world: &World) {
        let lists = [&mut self.solid, &mut self.with_entity, &mut self.other];
        for block in lists.into_iter().flatten() {
            block.previous = world.block(block.to[0], block.to[1], block.to[2]);
        }
    }
}

/// What `/clone` takes from a block entity.
struct CloneData {
    tag: Tag,
    /// Sunrise's own, which no block entity data shows.
    stack_limit: Option<u32>,
    /// A hopper's `TransferCooldown`, which `tag` holds for the vanilla block only.
    hopper_cooldown: Option<i32>,
}

impl CloneBlock {
    fn new(to: [i32; 3], state: BlockStateId, data: Option<CloneData>) -> Self {
        Self {
            to,
            state,
            data,
            previous: state,
        }
    }
}

/// The flags of a placed block; a barrier always goes in with the strict ones.
fn clone_flags(strict: bool) -> i32 {
    let skipped = if strict {
        flags::UPDATE_SKIP_ALL_SIDEEFFECTS
    } else {
        0
    };
    flags::UPDATE_CLIENTS | skipped
}

impl crate::game::ServerGame<'_> {
    /// Adds the block at `from` to the list `CloneCommands` puts it in.
    pub(in crate::game::server_side) fn collect_clone_block(
        &mut self,
        lp: &mut crate::game::server_side::ServerTurn,
        blocks: &mut CloneBlocks,
        from: [i32; 3],
        to: [i32; 3],
    ) {
        self.ensure_stateful_entity_table(lp);
        let state = lp.common.lv.world.block(from[0], from[1], from[2]);
        let data = self.clone_data(lp, from);
        // `getBlockEntity` makes the one a block should have and does not, which a factory that
        // reads the state may answer with none.
        let has_entity = data.is_some()
            || !(lp.common.lv.world.block_entities).stateful_entity(state.0)
                && self.common.res.facts().get(state).block_entity
            || self.new_block_entity_for_state(lp, state).is_some();
        let facts = self.common.res.facts().get(state);
        let list = if has_entity {
            &mut blocks.with_entity
        } else if facts.solid_render || facts.full_collision {
            &mut blocks.solid
        } else {
            blocks.clear.push_front(from);
            blocks.other.push(CloneBlock::new(to, state, None));
            return;
        };
        list.push(CloneBlock::new(to, state, data));
        blocks.clear.push_back(from);
    }
    /// A move's source: every block a barrier first, then air.
    pub(in crate::game::server_side) fn clear_clone_source(
        &mut self,
        lp: &mut crate::game::server_side::ServerTurn,
        blocks: &CloneBlocks,
        strict: bool,
    ) -> R<()> {
        self.set_clone_barriers(lp, blocks.clear.iter().copied())?;
        let air = lp.common.lv.world.air;
        let flags = if strict {
            clone_flags(strict)
        } else {
            flags::UPDATE_ALL
        };
        for from in &blocks.clear {
            self.set_clone_block(lp, *from, air, flags)?;
        }
        Ok(())
    }
    /// Places the blocks and tells their neighbours; how many `Level.setBlock` calls placed one.
    pub(in crate::game::server_side) fn place_clone_blocks(
        &mut self,
        lp: &mut crate::game::server_side::ServerTurn,
        mut blocks: CloneBlocks,
        strict: bool,
    ) -> R<i32> {
        let flags = clone_flags(strict);
        self.set_clone_barriers(lp, blocks.iter().rev().map(|block| block.to))?;
        let mut count = 0;
        for block in blocks.iter() {
            count += i32::from(self.set_clone_block(lp, block.to, block.state, flags)?);
        }
        for block in &mut blocks.with_entity {
            if let Some(data) = block.data.take() {
                self.load_clone_data(lp, block.to, data);
            }
            // A block `onPlace` turned into another is replaced, and drops what it holds.
            self.set_clone_block(lp, block.to, block.state, flags)?;
        }
        if !strict {
            for block in blocks.iter().rev() {
                self.update_neighbours_on_block_set(lp, block.to, block.previous)?;
            }
        }
        Ok(count)
    }
    /// Makes every cell a barrier with no side effect, its block entity gone and nothing dropped.
    fn set_clone_barriers(
        &mut self,
        lp: &mut crate::game::server_side::ServerTurn,
        cells: impl Iterator<Item = [i32; 3]>,
    ) -> R<()> {
        let registry = self.common.pack.assets.registry;
        let barrier = (registry.default_state("minecraft:barrier"))
            .ok_or_else(|| err("commands.clone.failed", &[]))?;
        self.ensure_stateful_entity_table(lp);
        self.sculk_prepare(lp);
        let cells: Vec<_> = cells.collect();
        for &pos in &cells {
            self.drop_block_entity(lp, pos);
        }
        self.with_level(lp, |b, level, ticks| {
            for [x, y, z] in cells {
                b.set_block(
                    level,
                    ticks,
                    BlockPos::new(x, y, z),
                    barrier,
                    clone_flags(true),
                );
            }
        });
        self.process_clone_events(lp)
    }
    /// `Level.setBlock`, with the new block's own block entity in place after it.
    fn set_clone_block(
        &mut self,
        lp: &mut crate::game::server_side::ServerTurn,
        pos: [i32; 3],
        state: BlockStateId,
        flags: i32,
    ) -> R<bool> {
        let placed = self.set_block_live(lp, pos, state, flags, true);
        self.process_clone_events(lp)?;
        let landed = lp.common.lv.world.block(pos[0], pos[1], pos[2]);
        self.sculk_place_entity(lp, landed);
        Ok(placed)
    }
    fn process_clone_events(&mut self, lp: &mut crate::game::server_side::ServerTurn) -> R<()> {
        self.server_process_level_events(lp)
            .map_err(|e| CommandError::new(Text::literal(e.to_string())))
    }
    fn clone_data(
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
    /// `loadCustomOnly`, then `setComponents`, on the block entity of the block now at `pos`.
    fn load_clone_data(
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
}
