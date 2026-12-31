// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use crate::{Error, invalid};

/// The largest [`Window`] size: both queues' slots stay addressable.
pub const MAX_WINDOW: usize = isize::MAX as usize / 32;

/// The minimum and maximum of the last `size` values added, exact, in
/// amortised O(1) time per value and fixed memory.
///
/// Two monotonic queues of candidates: a value can only ever be the window's
/// maximum if no later value is at least as large, so when x arrives every
/// queued maximum candidate ≤ x is dropped from the back, and one that has
/// left the window is dropped from the front. Each value enters and leaves
/// each queue once. The minimum is the mirror image.
///
/// Method: the monotonic wedge of D. Lemire, "Streaming maximum-minimum
/// filter using no more than three comparisons per element", Nordic Journal
/// of Computing 13(4), 2006.
///
/// Ties: when x equals a queued candidate the older one is dropped and x is
/// kept. +0 and −0 compare equal and either may be returned for the other.
/// NaN and ±Inf are skipped, counted, and take no slot.
///
/// Both queues live in one buffer of 2·size slots allocated by
/// [`Window::new`]; [`Window::add`] and [`Window::reset`] never allocate.
#[derive(Clone, Debug)]
pub struct Window {
    size: usize,
    buf: Box<[Slot]>,
    maxq: Deque, // decreasing values: front is the maximum
    minq: Deque, // increasing values: front is the minimum
    n: i64,      // values accepted since reset; the next one gets index n
    skipped: i64,
}

/// One queued candidate: its value and its index in the stream.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Slot {
    pub(crate) i: i64,
    pub(crate) x: f64,
}

/// A fixed-capacity ring of slots at `base..base+size` of the shared buffer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Deque {
    base: usize,
    pub(crate) head: usize,
    pub(crate) count: usize,
}

impl Deque {
    fn at(&self, k: usize, size: usize) -> usize {
        let mut k = k + self.head;
        if k >= size {
            k -= size;
        }
        self.base + k
    }
}

impl Window {
    /// A window over the last `size` values, 1 ≤ size ≤ [`MAX_WINDOW`].
    pub fn new(size: usize) -> Result<Window, Error> {
        if !(1..=MAX_WINDOW).contains(&size) {
            return Err(invalid("size", size, "1..MAX_WINDOW"));
        }
        Ok(Window {
            size,
            buf: vec![Slot::default(); 2 * size].into_boxed_slice(),
            maxq: Deque {
                base: 0,
                head: 0,
                count: 0,
            },
            minq: Deque {
                base: size,
                head: 0,
                count: 0,
            },
            n: 0,
            skipped: 0,
        })
    }

    fn front(&self, q: Deque) -> Slot {
        self.buf[q.base + q.head]
    }

    fn back(&self, q: Deque) -> Slot {
        self.buf[q.at(q.count - 1, self.size)]
    }

    /// Appends `x`, dropping the oldest value once the window is full. NaN
    /// and ±Inf are skipped. It does not allocate.
    pub fn add(&mut self, x: f64) {
        if !x.is_finite() {
            self.skipped += 1;
            return;
        }
        let i = self.n;
        self.n += 1;
        let size = self.size;
        // Expire first, so the push below never exceeds the capacity.
        let old = i - size as i64;
        for q in [&mut self.maxq, &mut self.minq] {
            if q.count > 0 && self.buf[q.base + q.head].i <= old {
                q.head = q.at(1, size) - q.base;
                q.count -= 1;
            }
        }
        while self.maxq.count > 0 && self.back(self.maxq).x <= x {
            self.maxq.count -= 1;
        }
        while self.minq.count > 0 && self.back(self.minq).x >= x {
            self.minq.count -= 1;
        }
        let s = Slot { i, x };
        for q in [&mut self.maxq, &mut self.minq] {
            self.buf[q.at(q.count, size)] = s;
            q.count += 1;
        }
    }

    /// The largest value in the window, NaN when it is empty.
    pub fn max(&self) -> f64 {
        if self.maxq.count == 0 {
            f64::NAN
        } else {
            self.front(self.maxq).x
        }
    }

    /// The smallest value in the window, NaN when it is empty.
    pub fn min(&self) -> f64 {
        if self.minq.count == 0 {
            f64::NAN
        } else {
            self.front(self.minq).x
        }
    }

    /// The number of values in the window: those added since reset, up to
    /// [`Window::size`].
    pub fn len(&self) -> usize {
        if self.n < self.size as i64 {
            self.n as usize
        } else {
            self.size
        }
    }

    /// Whether the window holds no value.
    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// The window's capacity in values.
    pub fn size(&self) -> usize {
        self.size
    }

    /// The number of non-finite values refused.
    pub fn skipped(&self) -> i64 {
        self.skipped
    }

    /// Empties the window and zeroes the skip count, keeping its buffer.
    pub fn reset(&mut self) {
        (self.maxq.head, self.maxq.count) = (0, 0);
        (self.minq.head, self.minq.count) = (0, 0);
        (self.n, self.skipped) = (0, 0);
    }

    #[cfg(test)]
    pub(crate) fn queues(&self) -> (Deque, Deque) {
        (self.maxq, self.minq)
    }

    #[cfg(test)]
    pub(crate) fn front_index(&self, max: bool) -> i64 {
        self.front(if max { self.maxq } else { self.minq }).i
    }

    #[cfg(test)]
    pub(crate) fn buf_ptr(&self) -> *const Slot {
        self.buf.as_ptr()
    }
}
