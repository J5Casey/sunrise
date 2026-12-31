//! The dropped entities a mob can sense during its turn.
use super::{Mob, MobWorld};
use crate::entities::ItemEntity;
use crate::fast_hash::FxHashMap;
use crate::items::ItemStack;
use crate::store::{
    base::EntityBase,
    column::SlotColumn,
    entity_store::EntityStore,
    family::Family,
    key::EntityKey,
    occupant::ServerOccupant,
    query::{FamilyTest, QueryControl, QueryHit, QueryRoute},
};
use mod_api::EntityId;
use std::sync::{Arc, Mutex, Weak};
use sunrise_core::geometry::{Aabb, Vec3};

type TrackedPositions = Mutex<FxHashMap<EntityKey, Weak<TrackedPosition>>>; // LOOKUP

#[derive(Debug)]
struct TrackedPosition {
    key: EntityKey,
    value: Mutex<Vec3>,
    registry: Weak<TrackedPositions>,
}

impl Drop for TrackedPosition {
    fn drop(&mut self) {
        if let Some(registry) = self.registry.upgrade() {
            let mut entries = registry.lock().unwrap();
            if entries
                .get(&self.key)
                .is_some_and(|entry| std::ptr::eq(entry.as_ptr(), self))
            {
                entries.remove(&self.key);
            }
        }
    }
}

/// The identity and last position of an item remembered by a brain or tracker.
#[derive(Clone, Debug)]
pub struct RememberedDrop {
    pub id: EntityId,
    position: Arc<TrackedPosition>,
}

impl RememberedDrop {
    pub fn position(&self, items: Option<DroppedItems<'_>>) -> Vec3 {
        let current = items
            .and_then(|items| items.get(self.position.key))
            .filter(|(_, base)| base.id == self.id)
            .map(|(_, base)| base.position());
        let mut last = self.position.value.lock().unwrap();
        if let Some(current) = current {
            *last = current;
        }
        *last
    }
}

impl PartialEq for RememberedDrop {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.position.key == other.position.key
    }
}

/// Positions retained by item memories. Only drops actually selected by a sensor
/// get a shared position, which their trackers can retain after removal.
#[derive(Default)]
pub struct DropTracks {
    positions: Arc<TrackedPositions>,
}

impl DropTracks {
    fn remember(&self, key: EntityKey, base: &EntityBase) -> RememberedDrop {
        let mut positions = self.positions.lock().unwrap();
        let position = positions
            .get(&key)
            .and_then(Weak::upgrade)
            .unwrap_or_else(|| {
                let position = Arc::new(TrackedPosition {
                    key,
                    value: Mutex::new(base.position()),
                    registry: Arc::downgrade(&self.positions),
                });
                positions.insert(key, Arc::downgrade(&position));
                position
            });
        RememberedDrop {
            id: base.id,
            position,
        }
    }

    /// Freeze the current position before a tracked item leaves the level.
    pub fn record_departure(&self, key: EntityKey, position: Vec3) {
        let tracked = self.positions.lock().unwrap().get(&key).cloned();
        if let Some(last) = tracked.and_then(|last| last.upgrade()) {
            *last.value.lock().unwrap() = position;
        }
    }
}

/// Dropped entities and their current positions in one server level.
pub struct DroppedItems<'a> {
    store: &'a EntityStore<ServerOccupant>,
    items: &'a SlotColumn<ItemEntity>,
    tracks: Option<&'a DropTracks>,
}

impl<'a> DroppedItems<'a> {
    pub fn new(store: &'a EntityStore<ServerOccupant>, items: &'a SlotColumn<ItemEntity>) -> Self {
        Self {
            store,
            items,
            tracks: None,
        }
    }

    pub fn with_tracks(mut self, tracks: &'a DropTracks) -> Self {
        self.tracks = Some(tracks);
        self
    }

    pub fn remember(&self, id: EntityId) -> Option<RememberedDrop> {
        let key = self.store.by_id(id)?.entity_key()?;
        let (_, base) = self.get(key)?;
        let remembered = if let Some(tracks) = self.tracks {
            tracks.remember(key, base)
        } else {
            RememberedDrop {
                id,
                position: Arc::new(TrackedPosition {
                    key,
                    value: Mutex::new(base.position()),
                    registry: Weak::new(),
                }),
            }
        };
        Some(remembered)
    }

    /// Resolve a live drop by its generational key.
    pub fn get(&self, key: EntityKey) -> Option<(&'a ItemEntity, &'a EntityBase)> {
        let item = self.items.get(key)?;
        let base = self.store.base(key).filter(|base| !base.is_removed())?;
        Some((item, base))
    }

    /// Follow a remembered entity ID through the live level, without keeping a
    /// storage key across mob turns.
    pub fn by_id(&self, id: EntityId) -> Option<(&'a ItemEntity, &'a EntityBase)> {
        self.get(self.store.by_id(id)?.entity_key()?)
    }

    /// `Level.getEntitiesOfClass(ItemEntity.class, area)`, in section order.
    pub fn in_box(&self, area: Aabb) -> Vec<EntityKey> {
        let mut keys = Vec::new();
        self.visit_in_box(area, |key, _, _| keys.push(key));
        keys
    }

    fn visit_in_box(
        &self,
        area: Aabb,
        mut visit: impl FnMut(EntityKey, &'a ItemEntity, &'a EntityBase),
    ) {
        self.store.visit(
            area,
            QueryRoute::Typed {
                test: &FamilyTest(Family::Item),
                max: 0,
            },
            |hit| {
                if let QueryHit::Occupant(ServerOccupant::Entity(key)) = hit
                    && let Some((item, base)) = self.get(key)
                    && item.bounds_at(base.position()).intersects(area)
                {
                    visit(key, item, base);
                }
                QueryControl::Continue
            },
        );
    }

    /// `NearestItemSensor.doTick`: sort by distance, keeping the level's
    /// order on ties, then ask the mob's pickup rule and its line of sight.
    pub fn nearest_wanted(
        &self,
        mob: &Mob,
        base: &EntityBase,
        world: &MobWorld<'_>,
        mut wants: impl FnMut(&ItemStack) -> bool,
    ) -> Option<EntityId> {
        let at = base.position();
        let bounds = mob.bounds(base).inflate(Vec3::new(32.0, 16.0, 32.0));
        let mut nearby = Vec::new();
        self.visit_in_box(bounds, |_, item, base| {
            let position = base.position();
            let distance = position.distance_squared(at);
            nearby.push((distance, base.id, position, &item.stack));
        });
        nearby.sort_by(|a, b| a.0.total_cmp(&b.0));
        let eye = Vec3::new(at.x, mob.eye_y(base), at.z);
        nearby.into_iter().find_map(|(distance, id, pos, stack)| {
            let item_eye = Vec3::new(pos.x, pos.y + ItemEntity::EYE_HEIGHT, pos.z);
            (wants(stack) && distance < 32.0 * 32.0 && world.line_of_sight(eye, item_eye))
                .then_some(id)
        })
    }
}
