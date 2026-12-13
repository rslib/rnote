/// The resolved link graph, as adjacency lists indexed by file ID.
///
/// IDs are the SQLite rowids of `files`, so the lists stay small and need no
/// path strings. Edges are deduplicated per source.
#[derive(Debug, Default)]
pub struct Graph {
    out: Vec<Vec<u32>>,
    back: Vec<Vec<u32>>,
}

impl Graph {
    fn grow(&mut self, id: u32) {
        let n = id as usize + 1;
        if self.out.len() < n {
            self.out.resize_with(n, Vec::new);
            self.back.resize_with(n, Vec::new);
        }
    }

    /// Replaces the outgoing edges of `src`.
    pub fn set_out(&mut self, src: u32, mut dsts: Vec<u32>) {
        dsts.sort_unstable();
        dsts.dedup();
        dsts.retain(|&d| d != src);
        self.grow(src);
        for &d in &dsts {
            self.grow(d);
        }
        let old = std::mem::take(&mut self.out[src as usize]);
        for d in old {
            self.back[d as usize].retain(|&s| s != src);
        }
        for &d in &dsts {
            let b = &mut self.back[d as usize];
            if let Err(i) = b.binary_search(&src) {
                b.insert(i, src);
            }
        }
        dsts.shrink_to_fit();
        self.out[src as usize] = dsts;
    }

    pub fn out(&self, id: u32) -> &[u32] {
        self.out.get(id as usize).map_or(&[], Vec::as_slice)
    }

    pub fn back(&self, id: u32) -> &[u32] {
        self.back.get(id as usize).map_or(&[], Vec::as_slice)
    }

    /// Files within `depth` link steps of `id`, either way, without `id` itself.
    pub fn nearby(&self, id: u32, depth: usize) -> Vec<u32> {
        let mut seen = std::collections::HashSet::from([id]);
        let mut found = Vec::new();
        let mut ring = vec![id];
        for _ in 0..depth {
            let mut next = Vec::new();
            for &n in &ring {
                for &m in self.out(n).iter().chain(self.back(n)) {
                    if seen.insert(m) {
                        found.push(m);
                        next.push(m);
                    }
                }
            }
            ring = next;
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_back_edges_in_step() {
        let mut g = Graph::default();
        g.set_out(1, vec![2, 3, 3, 1]);
        g.set_out(4, vec![2]);
        assert_eq!(g.out(1), [2, 3]);
        assert_eq!(g.back(2), [1, 4]);
        g.set_out(1, vec![3]);
        assert_eq!(g.back(2), [4]);
        assert_eq!(g.nearby(4, 2), [2]);
        assert_eq!(g.nearby(3, 2), [1]);
        assert!(g.out(99).is_empty());
    }
}
