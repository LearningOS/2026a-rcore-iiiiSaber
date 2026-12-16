//! Implementation of [`PageTableEntry`] and [`PageTable`].

use super::{
    frame_alloc, FrameTracker, PhysAddr, PhysPageNum, StepByOne, VPNRange, VirtAddr, VirtPageNum,
};
use crate::config::PAGE_SIZE;
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use bitflags::*;

bitflags! {
    /// page table entry flags
    pub struct PTEFlags: u8 {
        /// Valid
        const V = 1 << 0;
        /// Readable
        const R = 1 << 1;
        /// Writable
        const W = 1 << 2;
        /// eXecutable
        const X = 1 << 3;
        /// User
        const U = 1 << 4;
        /// Global
        const G = 1 << 5;
        /// Accessed
        const A = 1 << 6;
        /// Dirty
        const D = 1 << 7;
    }
}

#[derive(Copy, Clone)]
#[repr(C)]
/// page table entry structure
pub struct PageTableEntry {
    /// bits of page table entry
    pub bits: usize,
}

impl PageTableEntry {
    /// Create a new page table entry
    pub fn new(ppn: PhysPageNum, flags: PTEFlags) -> Self {
        PageTableEntry {
            bits: ppn.0 << 10 | flags.bits as usize,
        }
    }
    /// Create an empty page table entry
    pub fn empty() -> Self {
        PageTableEntry { bits: 0 }
    }
    /// Get the physical page number from the page table entry
    pub fn ppn(&self) -> PhysPageNum {
        (self.bits >> 10 & ((1usize << 44) - 1)).into()
    }
    /// Get the flags from the page table entry
    pub fn flags(&self) -> PTEFlags {
        PTEFlags::from_bits(self.bits as u8).unwrap()
    }
    /// The page pointered by page table entry is valid?
    pub fn is_valid(&self) -> bool {
        (self.flags() & PTEFlags::V) != PTEFlags::empty()
    }
    /// The page pointered by page table entry is readable?
    pub fn readable(&self) -> bool {
        (self.flags() & PTEFlags::R) != PTEFlags::empty()
    }
    /// The page pointered by page table entry is writable?
    pub fn writable(&self) -> bool {
        (self.flags() & PTEFlags::W) != PTEFlags::empty()
    }
    /// The page pointered by page table entry is executable?
    pub fn executable(&self) -> bool {
        (self.flags() & PTEFlags::X) != PTEFlags::empty()
    }
}

/// page table structure
pub struct PageTable {
    root_ppn: PhysPageNum,
    frames: Vec<PageTableFrame>,
}

struct PageTableFrame {
    _frame: FrameTracker,
    parent: Option<(PhysPageNum, usize)>,
}

impl PageTable {
    /// Create a new page table, requiring an available root frame.
    pub fn new() -> Self {
        let frame = frame_alloc().unwrap();
        PageTable {
            root_ppn: frame.ppn,
            frames: vec![PageTableFrame {
                _frame: frame,
                parent: None,
            }],
        }
    }
    /// Temporarily used to get arguments from user space.
    pub fn from_token(satp: usize) -> Self {
        Self {
            root_ppn: PhysPageNum::from(satp & ((1usize << 44) - 1)),
            frames: Vec::new(),
        }
    }
    /// Find PageTableEntry by VirtPageNum, create a frame for a 4KB page table if not exist
    fn find_pte_create(&mut self, vpn: VirtPageNum) -> Option<&mut PageTableEntry> {
        let idxs = vpn.indexes();
        let mut ppn = self.root_ppn;
        let mut result: Option<&mut PageTableEntry> = None;
        for (i, idx) in idxs.iter().enumerate() {
            let pte = &mut ppn.get_pte_array()[*idx];
            if i == 2 {
                result = Some(pte);
                break;
            }
            if !pte.is_valid() {
                let frame = frame_alloc()?;
                *pte = PageTableEntry::new(frame.ppn, PTEFlags::V);
                self.frames.push(PageTableFrame {
                    _frame: frame,
                    parent: Some((ppn, *idx)),
                });
            }
            ppn = pte.ppn();
        }
        result
    }
    /// Find PageTableEntry by VirtPageNum
    fn find_pte(&self, vpn: VirtPageNum) -> Option<&mut PageTableEntry> {
        let idxs = vpn.indexes();
        let mut ppn = self.root_ppn;
        let mut result: Option<&mut PageTableEntry> = None;
        for (i, idx) in idxs.iter().enumerate() {
            let pte = &mut ppn.get_pte_array()[*idx];
            if i == 2 {
                result = Some(pte);
                break;
            }
            if !pte.is_valid() {
                return None;
            }
            ppn = pte.ppn();
        }
        result
    }
    /// Map a page, requiring enough frames for any new tables.
    #[allow(unused)]
    pub fn map(&mut self, vpn: VirtPageNum, ppn: PhysPageNum, flags: PTEFlags) {
        self.try_map(vpn, ppn, flags)
            .expect("out of memory allocating a page table");
    }

    fn try_map(&mut self, vpn: VirtPageNum, ppn: PhysPageNum, flags: PTEFlags) -> Option<()> {
        let pte = self.find_pte_create(vpn)?;
        assert!(!pte.is_valid(), "vpn {:?} is mapped before mapping", vpn);
        *pte = PageTableEntry::new(ppn, flags | PTEFlags::V);
        Some(())
    }

    /// Map fresh frames after the caller has checked the range for overlap.
    pub(super) fn map_framed_range(
        &mut self,
        range: VPNRange,
        flags: PTEFlags,
    ) -> Option<BTreeMap<VirtPageNum, FrameTracker>> {
        let old_frame_count = self.frames.len();
        let mut data_frames = BTreeMap::new();
        let result = range.into_iter().try_for_each(|vpn| {
            let frame = frame_alloc()?;
            self.try_map(vpn, frame.ppn, flags)?;
            data_frames.insert(vpn, frame);
            Some(())
        });
        if result.is_none() {
            for &vpn in data_frames.keys() {
                self.unmap(vpn);
            }
            // Undo new page-table links from the leaves toward the root.
            for table in self.frames.drain(old_frame_count..).rev() {
                let (parent, index) = table.parent.unwrap();
                parent.get_pte_array()[index] = PageTableEntry::empty();
            }
            return None;
        }
        Some(data_frames)
    }
    /// remove the map between virtual page number and physical page number
    #[allow(unused)]
    pub fn unmap(&mut self, vpn: VirtPageNum) {
        let pte = self.find_pte(vpn).unwrap();
        assert!(pte.is_valid(), "vpn {:?} is invalid before unmapping", vpn);
        *pte = PageTableEntry::empty();
    }
    /// get the page table entry from the virtual page number
    pub fn translate(&self, vpn: VirtPageNum) -> Option<PageTableEntry> {
        self.find_pte(vpn).filter(|pte| pte.is_valid()).copied()
    }

    /// Resolve a user address for the requested access using the kernel's identity mapping.
    pub(crate) fn translate_user_addr(&self, addr: usize, access: PTEFlags) -> Option<PhysAddr> {
        let va = VirtAddr::from_canonical(addr)?;
        let pte = self.translate(va.floor())?;
        let flags = pte.flags();
        // Sv39 reserves writable entries that lack read permission.
        if !flags.contains(PTEFlags::U | access) || flags.contains(PTEFlags::W) && !pte.readable() {
            return None;
        }
        let page: PhysAddr = pte.ppn().into();
        Some(PhysAddr(page.0 + va.page_offset()))
    }

    /// Copy to user memory after validating the entire destination range.
    pub(crate) fn copy_to_user(&self, start: usize, mut data: &[u8]) -> Option<()> {
        let end = start.checked_add(data.len())?;
        let mut spans = Vec::new();
        let mut addr = start;
        while addr < end {
            let pa = self.translate_user_addr(addr, PTEFlags::W)?;
            let len = (PAGE_SIZE - addr % PAGE_SIZE).min(end - addr);
            spans.push((pa, len));
            addr += len;
        }
        for (pa, len) in spans {
            let (chunk, rest) = data.split_at(len);
            // The validated user frame is writable through the kernel's identity mapping.
            unsafe { core::ptr::copy_nonoverlapping(chunk.as_ptr(), pa.0 as *mut u8, len) };
            data = rest;
        }
        Some(())
    }
    /// get the token from the page table
    pub fn token(&self) -> usize {
        8usize << 60 | self.root_ppn.0
    }
}

/// Translate&Copy a ptr[u8] array with LENGTH len to a mutable u8 Vec through page table
pub fn translated_byte_buffer(token: usize, ptr: *const u8, len: usize) -> Vec<&'static mut [u8]> {
    let page_table = PageTable::from_token(token);
    let mut start = ptr as usize;
    let end = start + len;
    let mut v = Vec::new();
    while start < end {
        let start_va = VirtAddr::from(start);
        let mut vpn = start_va.floor();
        let ppn = page_table.translate(vpn).unwrap().ppn();
        vpn.step();
        let mut end_va: VirtAddr = vpn.into();
        end_va = end_va.min(VirtAddr::from(end));
        if end_va.page_offset() == 0 {
            v.push(&mut ppn.get_bytes_array()[start_va.page_offset()..]);
        } else {
            v.push(&mut ppn.get_bytes_array()[start_va.page_offset()..end_va.page_offset()]);
        }
        start = end_va.into();
    }
    v
}
