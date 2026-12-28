//! Listing buffers kept between uses: a fresh one per directory was 4.1 GiB of allocations a scan.

use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::handle::Buffer;

#[derive(Debug, Default)]
pub struct Buffers(Mutex<Vec<Buffer>>);

impl Buffers {
    #[must_use]
    pub fn take(&self) -> Buffer {
        self.kept().pop().unwrap_or_default()
    }

    /// A buffer that is not given back is only lost to the next taker.
    pub fn give(&self, buffer: Buffer) {
        self.kept().push(buffer);
    }

    #[cfg(windows)]
    #[cfg(test)]
    pub(crate) fn count(&self) -> usize {
        self.kept().len()
    }

    fn kept(&self) -> MutexGuard<'_, Vec<Buffer>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(windows)]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Tree;

    #[test]
    fn buffer_given_back_is_the_one_taken_next() {
        let tree = Tree::new();
        tree.file("a.tmp", 1);
        let buffers = Buffers::default();
        let mut used = buffers.take();
        tree.open("").each_entry(&mut used, |_| {}).unwrap();
        let address = used.address();

        buffers.give(used);
        let (again, fresh) = (buffers.take(), buffers.take());

        assert_eq!(again.address(), address);
        assert_ne!(fresh.address(), address);
        assert_eq!(buffers.count(), 0);
    }
}
