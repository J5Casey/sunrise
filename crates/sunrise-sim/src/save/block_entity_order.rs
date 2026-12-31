//! A saved block entity's place in its chunk's load and save order.
use super::{Chunk, Tag, block_entity_pos, number};

/// `BlockEntity.getPosFromTag`: the saved `x`, `y`, `z`, moved into `chunk` when the tag names
/// another chunk, so the load order lists the block entity where it loads.
pub(super) fn saved_at(e: &Tag, chunk: [i32; 2]) -> Option<(i32, i32, i32)> {
    let int = |k: &str| number(e.get(k)).map(|v| v as i32);
    Some(block_entity_pos((int("x")?, int("y")?, int("z")?), chunk))
}

/// The order `ChunkAccess.getBlockEntitiesPos` visits `live` (both modelled and raw block
/// entities): entries present when the chunk loaded enter the map first in their saved order,
/// followed by any added since.
pub(super) fn save_order(chunk: &Chunk, live: &[(i32, i32, i32)]) -> Vec<(i32, i32, i32)> {
    let mut here: Vec<_> = live.to_vec();
    here.sort_unstable();
    here.dedup();
    if here.len() < 2 {
        return here;
    }
    let mut put: Vec<_> = chunk
        .saved
        .as_deref()
        .into_iter()
        .flat_map(|saved| {
            let ordered = saved.block_entity_order.as_slice();
            let fallback = ordered
                .is_empty()
                .then(|| saved.block_entity_sources.iter().map(|(p, _)| *p));
            ordered
                .iter()
                .copied()
                .chain(fallback.into_iter().flatten())
        })
        .filter(|p| here.binary_search(p).is_ok())
        .collect();
    put.extend(here);
    sunrise_level::block_entities::chunk_save_order(put)
}
