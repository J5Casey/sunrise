//! Allays on the logical side: the allay's tick, its liked player and its delivery, on `MobLevel`.
use crate::mob_level::MobLevel;
use sunrise_core::{geometry::Vec3, random::RandomSource};
use sunrise_items::items::ItemStack;
use sunrise_sim::{
    mobs::{Species, allay, mob_read},
    store::key::EntityKey,
};

/// A player an allay can like: where they stand and where their eyes are.
pub struct AllayPlayer {
    pub position: Vec3,
    pub eye: [f64; 3],
    pub spectator: bool,
}

/// What the allay tick calls beyond `MobLevel`.
pub trait AllayLevel: MobLevel {
    /// The UUID of the host's own player, if the level has one.
    fn level_player_uuid(&self) -> Option<[i32; 4]>;
    /// The host's own player (`ServerLevel.getPlayers` first), none for a server without one.
    fn host_player(&self) -> Option<AllayPlayer>;
    /// The guest in the level with this UUID who is not a spectator (`lan_present`).
    fn guest_player(&self, uuid: [i32; 4]) -> Option<AllayPlayer>;
    /// The level's dimension id.
    fn dimension_id(&self) -> &'static str;
    /// `LevelSound` bound to mob `key`, as `Level.playSound(null, mob, ...)`.
    fn play_mob_bound_sound(
        &mut self,
        key: EntityKey,
        event: &str,
        source: usize,
        volume: f32,
        pitch: f32,
        except_actor: bool,
    );
    /// The mod and advancement trigger for each player in the level with this UUID who is not a spectator.
    fn trigger_block(&mut self, uuid: [i32; 4], name: &str, pos: [i32; 3], stack: &ItemStack);
    /// `new ItemEntity(level, x, y, z, stack, dx, dy, dz)`.
    fn spawn_item(
        &mut self,
        stack: ItemStack,
        position: [f64; 3],
        velocity: [f64; 3],
        pickup_delay: i32,
    );
}

pub fn tick_allays(level: &mut impl AllayLevel) {
    let griefing = level.mob_griefing();
    let allays: Vec<EntityKey> = level.parts().mobs.species_keys(Species::Allay);
    for key in allays {
        if !level.was_ticked(key) {
            continue;
        }
        let (id, loots, no_ai, reach, seeking) = {
            let p = level.parts();
            let Some(r) = mob_read(p.mobs, p.store, key) else {
                continue;
            };
            if !r.synced.alive() || r.mob.extra.main_hand_stack().is_none() {
                continue;
            }
            (
                r.base.id.get(),
                r.mob.can_pick_up_loot(),
                r.synced.no_ai(),
                allay::pickup_reach(r.mob.bounds(r.base)),
                allay::wanted_item(r.mob).is_some(),
            )
        };
        // Mob.aiStep takes each eligible drop from one level-order list.
        let mut took_item = false;
        if loots && level.entity_grief(id, griefing) {
            for item_key in level.parts().dropped_in(reach) {
                let before = {
                    let p = level.parts();
                    let (Some(item), Some(m)) = (p.dropped.get(item_key), p.mobs.get(key)) else {
                        continue;
                    };
                    if item.pickup_delay != 0
                        || p.store.base(item_key).is_none_or(|base| base.is_removed())
                        || !allay::wants_item(m, &item.stack)
                    {
                        continue;
                    }
                    item.clone()
                };
                // InventoryCarrier.pickUpItem credits the thrower before inserting the stack.
                level.on_item_pickup(key, &before);
                let taken = {
                    let p = level.parts();
                    let (Some(item), Some(m)) = (p.dropped.get(item_key), p.mobs.get_mut(key))
                    else {
                        continue;
                    };
                    if p.store.base(item_key).is_none_or(|base| base.is_removed())
                        || item.stack_revision != before.stack_revision
                        || !allay::wants_item(m, &item.stack)
                    {
                        continue;
                    }
                    let max = m.kind.inventory_stack_limit(&item.stack);
                    m.extra.allay.as_mut().unwrap().add(item.stack.clone(), max)
                };
                if taken == 0 {
                    continue;
                }
                took_item = true;
                let mut packet_item = before;
                packet_item.stack.count = taken;
                level.take(id, item_key, &packet_item);
                let Some(item) = level.parts().dropped.get_mut(item_key) else {
                    continue;
                };
                item.stack.count -= taken;
                if item.stack.count == 0 {
                    level.discard_item(item_key);
                } else {
                    level.sync_item_stack(item_key);
                }
            }
        }
        if !no_ai && !seeking && !took_item {
            allay_deliver(level, key);
        }
    }
}

/// The UUID of the player an allay likes (`LIKED_PLAYER`).
fn allay_liked_uuid(level: &mut impl AllayLevel, key: EntityKey) -> [i32; 4] {
    let owner = level.parts().mobs.get(key).and_then(|m| m.extra.owner);
    // An allay saved before its player was kept belongs to the host.
    owner
        .filter(|u| *u != [0, 0, 0, 1])
        .or(level.level_player_uuid())
        .unwrap_or([0, 0, 0, 1])
}

/// `AllayAi.getLikedPlayer`: the host or a guest of the level by UUID, not a spectator, within 64 blocks.
fn allay_liked_player(level: &mut impl AllayLevel, key: EntityKey) -> Option<Vec3> {
    let (tame, mob_position) = {
        let p = level.parts();
        let (m, base) = (p.mobs.get(key)?, p.store.base(key)?);
        (m.extra.tame, base.position())
    };
    if !tame {
        return None;
    }
    let uuid = allay_liked_uuid(level, key);
    let host = level
        .host_player()
        .filter(|p| !p.spectator && level.level_player_uuid().unwrap_or([0, 0, 0, 1]) == uuid)
        .map(|p| (p.position, p.eye));
    let found = host.or_else(|| level.guest_player(uuid).map(|p| (p.position, p.eye)));
    // The 64-block search uses the feet; the deposit point is the eyes (`new EntityTracker(player, true)`).
    found
        .filter(|(feet, _)| feet.distance_squared(mob_position) < 64.0 * 64.0)
        .map(|(_, eye)| Vec3::new(eye[0], eye[1], eye[2]))
}

/// `AllayAi.throwItem` when the allay is close enough to its deposit.
fn allay_deliver(level: &mut impl AllayLevel, key: EntityKey) {
    if level
        .parts()
        .mobs
        .get(key)
        .and_then(allay::inventory)
        .is_none()
    {
        return;
    }
    // AllayAi.getItemDepositPosition: the liked note block, else the player.
    let dimension = level.dimension_id();
    let noteblock = {
        let p = level.parts();
        let (Some(m), Some(base)) = (p.mobs.get_mut(key), p.store.base(key)) else {
            return;
        };
        allay::noteblock_deposit(m, base, dimension, |at| {
            &*p.facts.get(p.world.block(at[0], at[1], at[2])).name == "minecraft:note_block"
        })
    };
    let player = allay_liked_player(level, key);
    let (target, item, from, d, id) = {
        let p = level.parts();
        let (Some(m), Some(base)) = (p.mobs.get(key), p.store.base(key)) else {
            return;
        };
        let at = base.position();
        let target = match noteblock {
            Some(deposit) => Vec3::new(deposit[0], deposit[1], deposit[2]),
            None => match player.filter(|_| m.extra.tame) {
                Some(player) => player,
                None => return,
            },
        };
        let eye = Vec3::new(at.x, m.eye_y(base), at.z);
        if target.distance_squared(eye) >= 9.0 {
            return;
        }
        let Some(item) = allay::inventory(m).cloned() else {
            return;
        };
        // BehaviorUtils.throwItem: the vector runs from the allay's feet.
        (
            target,
            item,
            [at.x, at.y + m.eye_height() - 0.2, at.z],
            [target.x - at.x, target.y + 1.0 - at.y, target.z - at.z],
            base.id.get(),
        )
    };
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-6);
    let v = [d[0] / len * 0.2, d[1] / len * 0.3, d[2] / len * 0.2];
    // AllayAi.throwItem: the liked player hears of the block below the deposit.
    let below = [
        target.x.floor() as i32,
        (target.y - 1.0).floor() as i32,
        target.z.floor() as i32,
    ];
    let uuid = allay_liked_uuid(level, key);
    // AllayAi.throwItem: one item of the pocket stack, its components and all.
    let stack = ItemStack { count: 1, ..item };
    level.trigger_block(uuid, "minecraft:allay_drop_item_on_block", below, &stack);
    if let Some(m) = level.parts().mobs.get_mut(key) {
        m.extra.allay.as_mut().unwrap().take(1);
        allay::set_pickup_cooldown(m, Some(60));
    }
    // ItemEntity.setDefaultPickUpDelay.
    level.spawn_item(stack, from, v, 10);
    // BehaviorUtils.throwItem: ItemEntity.setThrower(the allay).
    let allay = level.mob_uuid(id);
    if let Some(thrown) = level.just_spawned_item() {
        thrown.thrower = Some(allay);
    }
    let p = level.parts();
    if p.game_time % 7 == 0 && p.world.random.get_mut().next_double() < 0.9 {
        const PITCHES: [f32; 16] = [
            0.5625, 0.625, 0.75, 0.9375, 1.0, 1.0, 1.125, 1.25, 1.5, 1.875, 2.0, 2.25, 2.5, 3.0,
            3.75, 4.0,
        ];
        let pitch = PITCHES[p.world.random.get_mut().next_int_bound(16).unwrap_or(4) as usize];
        level.play_mob_bound_sound(
            key,
            "minecraft:entity.allay.item_thrown",
            6,
            1.0,
            pitch,
            false,
        );
    }
}
