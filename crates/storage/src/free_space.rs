//! How much room each page of one heap has, as far as this process knows.
//! It is a tree of maxima, so the lowest page that fits a row is found
//! without looking at all of them. Nothing of it is on disk.

/// `tree[1]` is the root and the pages are the leaves from `width` on.
pub(crate) struct FreeSpace {
    width: usize,
    tree: Vec<u16>,
}

impl FreeSpace {
    pub fn new() -> FreeSpace { FreeSpace { width: 0, tree: Vec::new() } }

    fn at(&self, i: usize) -> u16 { self.tree.get(i).copied().unwrap_or(0) }

    /// Double the leaves until `page` has one.
    fn grow(&mut self, page: usize) {
        let width = page.saturating_add(1).next_power_of_two().max(64);
        let mut tree = vec![0; width.saturating_mul(2)];
        for (to, from) in tree.iter_mut().skip(width).zip(self.tree.iter().skip(self.width)) {
            *to = *from;
        }
        self.width = width;
        self.tree = tree;
        for i in (1..width).rev() { self.join(i); }
    }

    fn join(&mut self, i: usize) {
        let most = self.at(i.saturating_mul(2)).max(self.at(i.saturating_mul(2).saturating_add(1)));
        if let Some(node) = self.tree.get_mut(i) { *node = most; }
    }

    pub fn set(&mut self, page: u32, room: u16) {
        let page = page as usize;
        if page >= self.width {
            if room == 0 { return; }
            self.grow(page);
        }
        let mut i = self.width.saturating_add(page);
        if let Some(leaf) = self.tree.get_mut(i) { *leaf = room; }
        while i > 1 {
            i /= 2;
            self.join(i);
        }
    }

    /// The lowest page at or after `from` with at least `need` bytes of room.
    pub fn first(&self, need: u16, from: u32) -> Option<u32> {
        let need = need.max(1);
        let from = from as usize;
        if from >= self.width { return None; }
        let mut i = self.width.saturating_add(from);
        while self.at(i) < need {
            // On to the subtree right of this one.
            while i % 2 == 1 { i /= 2; }
            if i == 0 { return None; }
            i = i.saturating_add(1);
        }
        while i < self.width {
            let left = i.saturating_mul(2);
            i = if self.at(left) >= need { left } else { left.saturating_add(1) };
        }
        u32::try_from(i.saturating_sub(self.width)).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::FreeSpace;

    #[test]
    fn lowest_fit() {
        let mut free = FreeSpace::new();
        assert!(free.first(1, 0) == None);
        free.set(3, 100);
        free.set(200, 500);
        free.set(70, 50);
        assert!(free.first(1, 0) == Some(3));
        assert!(free.first(101, 0) == Some(200));
        assert!(free.first(1, 4) == Some(70));
        assert!(free.first(51, 4) == Some(200));
        assert!(free.first(501, 0) == None);
        assert!(free.first(1, 201) == None);
        assert!(free.first(1, 1_000_000) == None);
        free.set(3, 0);
        assert!(free.first(1, 0) == Some(70));
    }
}
