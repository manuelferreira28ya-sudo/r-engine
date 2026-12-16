//! Server Terrain replication. A join shares immutable chunk contents. Later frames send the set of cells
//! written, so edits made only on a client stay local until the server updates those cells or clears Terrain.
//! See loopback_tests::terrain_edits_reach_the_client_by_cell, measured on Studio 0.750.0.7502041.

use std::sync::Arc;
use super::{Cell, Chunk, Voxels, CHUNK, CHUNK_CELLS, FxHashMap, IVec3};

type Mask = [u64; CHUNK_CELLS / 64];

/// Present on a loopback server only. Physics consumes a separate set of dirty chunks.
#[derive(Default)]
pub(super) struct Outbox {
    clear: bool,
    changed: FxHashMap<IVec3, Box<Mask>>,
}

impl Outbox {
    pub(super) fn set(&mut self, key: IVec3, index: usize) {
        let bits = self.changed.entry(key).or_insert_with(|| Box::new([0; CHUNK_CELLS / 64]));
        bits[index / 64] |= 1 << (index % 64);
    }

    pub(super) fn clear(&mut self) {
        self.changed.clear();
        self.clear = true;
    }
}

struct Block {
    key: IVec3,
    /// None for a whole chunk (a join, or every cell written).
    mask: Option<Box<Mask>>,
    /// None when the last occupied cell was removed.
    data: Option<Arc<Chunk>>,
}

/// Kept immutable even if a server edits the same cells again before delivery.
pub struct Patch {
    clear: bool,
    blocks: Vec<Block>,
}

impl Voxels {
    pub(crate) fn snapshot(&mut self) -> Arc<Patch> {
        self.outbox.get_or_insert_with(Default::default);
        let blocks = self.chunks.iter().map(|(&key, data)| Block { key, mask: None, data: Some(data.clone()) }).collect();
        Arc::new(Patch { clear: true, blocks })
    }

    pub(crate) fn outgoing(&mut self) -> Option<Arc<Patch>> {
        let outbox = self.outbox.as_mut()?;
        if !outbox.clear && outbox.changed.is_empty() {
            return None;
        }
        let clear = std::mem::take(&mut outbox.clear);
        let blocks = std::mem::take(&mut outbox.changed).into_iter().map(|(key, bits)| {
            let mask = (!clear && !bits.iter().all(|&word| word == u64::MAX)).then_some(bits);
            Block { key, mask, data: self.chunks.get(&key).cloned() }
        }).collect();
        Some(Arc::new(Patch { clear, blocks }))
    }

    pub(crate) fn receive(&mut self, patch: &Patch) {
        if patch.clear {
            self.clear();
        }
        for Block { key, mask, data } in &patch.blocks {
            let Some(mask) = mask else {
                if let Some(old) = self.chunks.remove(key) {
                    self.changed_solids |= old.cells.iter().any(|c| c.material > super::WATER);
                    self.filled -= u64::from(old.filled);
                    self.wet -= u64::from(old.wet);
                }
                if let Some(new) = data {
                    self.changed_solids |= new.cells.iter().any(|c| c.material > super::WATER);
                    self.chunks.insert(*key, new.clone());
                    self.filled += u64::from(new.filled);
                    self.wet += u64::from(new.wet);
                }
                self.revision = self.revision.saturating_add(1);
                self.edits.insert(*key);
                continue;
            };
            for (word, &bits) in mask.iter().enumerate() {
                let mut bits = bits;
                while bits != 0 {
                    let at = word * 64 + bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    let i = at as i32;
                    let cell = *key * CHUNK + IVec3::new(i / (CHUNK * CHUNK), i / CHUNK % CHUNK, i % CHUNK);
                    let value = data.as_ref().map_or(Cell::EMPTY, |chunk| chunk.cells[at]);
                    let mixed = data.as_ref().and_then(|chunk| chunk.mixed.as_ref()).map_or(0, |bytes| bytes[at]);
                    self.set_channels(cell, value, mixed);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{GRASS, WATER};

    #[test]
    fn joins_and_in_flight_writes_hold_their_own_terrain_and_edits() {
        let mut server = Voxels::default();
        let mut a = Voxels::default();
        let mut b = Voxels::default();
        let spot = IVec3::new(-1, -3, 18);
        let solid = Cell { material: GRASS, occupancy: 62 };
        let pool = Cell { material: WATER, occupancy: 255 };
        server.set_channels(spot, solid, 191);
        let first = server.snapshot();
        server.set(spot, pool);
        let change = server.outgoing().unwrap();
        assert!(server.outgoing().is_none());
        server.set(spot, Cell::EMPTY);
        b.receive(&server.snapshot());
        assert_eq!(b.count(), 0);
        assert!(!b.has_water());
        a.receive(&first);
        assert_eq!((a.count(), a.get(spot), a.liquid(spot)), (1, solid, 191));
        a.set(spot - IVec3::X, solid);
        b.receive(&change);
        a.receive(&change);
        assert!(a.has_water() && b.has_water());
        assert_eq!((a.count(), a.get(spot), b.count(), b.get(spot)), (2, pool, 1, pool));
        a.receive(&server.outgoing().unwrap());
        assert!(!a.has_water());
        assert_eq!((a.count(), a.get(spot), a.get(spot - IVec3::X)), (1, Cell::EMPTY, solid));
        server.clear();
        server.set_channels(spot, solid, 177);
        a.receive(&server.outgoing().unwrap());
        assert_eq!((a.count(), a.get(spot - IVec3::X), a.liquid(spot)), (1, Cell::EMPTY, 177));
    }
}
