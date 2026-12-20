#[derive(Clone, Copy, Debug)]
pub struct Memory {
    end: *mut u8,
    size: u64,
}

impl Memory {
    #[allow(clippy::missing_safety_doc)]
    pub unsafe fn new(end: *mut u8, size: u64) -> Self {
        let addressable = (isize::MAX as u64).min(1 << 32);
        Memory {
            end,
            size: if end.is_null() {
                0
            } else {
                size.min(addressable)
            },
        }
    }

    pub fn size(self) -> u64 {
        self.size
    }

    pub fn contains(self, addr: u32, len: u64) -> bool {
        u64::from(addr)
            .checked_add(len)
            .is_some_and(|end| end <= self.size)
    }

    unsafe fn native(self, addr: u32, len: usize) -> *mut u8 {
        // SAFETY: in the memory (the caller's contract).
        unsafe { self.end.sub(addr as usize + len) }
    }

    pub fn get<T: Scalar>(self, addr: u32) -> T {
        if !self.contains(addr, T::SIZE as u64) {
            return T::default();
        }
        // SAFETY: in the memory (checked above).
        unsafe { T::load(self.native(addr, T::SIZE)) }
    }

    pub fn set<T: Scalar>(self, addr: u32, value: T) {
        if self.contains(addr, T::SIZE as u64) {
            // SAFETY: in the memory (checked above).
            unsafe { value.store(self.native(addr, T::SIZE)) }
        }
    }

    pub fn bytes(self, addr: u32, len: i32) -> Option<Vec<u8>> {
        let len = usize::try_from(len).ok()?;
        if !self.contains(addr, len as u64) {
            return None;
        }
        if len == 0 {
            return Some(Vec::new());
        }
        // SAFETY: in the memory (checked above).
        let native = unsafe { std::slice::from_raw_parts(self.native(addr, len), len) };
        Some(native.iter().rev().copied().collect())
    }

    pub fn set_bytes(self, addr: u32, bytes: &[u8]) {
        if !bytes.is_empty() && self.contains(addr, bytes.len() as u64) {
            // SAFETY: in the memory (checked above); `bytes` is a Rust slice, so it does not overlap it mutably.
            let native = unsafe {
                std::slice::from_raw_parts_mut(self.native(addr, bytes.len()), bytes.len())
            };
            for (to, from) in native.iter_mut().rev().zip(bytes) {
                *to = *from;
            }
        }
    }

    pub fn utf16(self, addr: u32, len: i32) -> Option<String> {
        let len = u32::try_from(len).ok()?;
        if !self.contains(addr, u64::from(len) * 2) {
            return None;
        }
        let units = (0..len).map(|i| self.get::<u16>(addr + 2 * i));
        Some(
            char::decode_utf16(units)
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect(),
        )
    }

    pub fn span<T>(
        self,
        addr: u32,
        count: i32,
        size: u32,
        read: impl Fn(u32) -> T,
    ) -> Option<Vec<T>> {
        let count = u32::try_from(count).ok()?;
        if !self.contains(addr, u64::from(count) * u64::from(size)) {
            return None;
        }
        Some((0..count).map(|i| read(addr + i * size)).collect())
    }

    pub fn out_span<T: Clone>(self, addr: u32, count: i32, size: u32, zero: T) -> Option<Vec<T>> {
        let count = u32::try_from(count).ok()?;
        self.contains(addr, u64::from(count) * u64::from(size))
            .then(|| vec![zero; count as usize])
    }
}

#[allow(clippy::missing_safety_doc)]
pub trait Scalar: Copy + Default + sealed::Sealed {
    const SIZE: usize;

    unsafe fn load(p: *const u8) -> Self;

    unsafe fn store(self, p: *mut u8);
}

mod sealed {
    pub trait Sealed {}
}

macro_rules! scalar {
    ($($t:ty),*) => {$(
        impl sealed::Sealed for $t {}

        impl Scalar for $t {
            const SIZE: usize = size_of::<$t>();

            unsafe fn load(p: *const u8) -> Self {
                // SAFETY: the caller's contract.
                <$t>::from_be_bytes(unsafe { p.cast::<[u8; size_of::<$t>()]>().read_unaligned() })
            }

            unsafe fn store(self, p: *mut u8) {
                // SAFETY: the caller's contract.
                unsafe { p.cast::<[u8; size_of::<$t>()]>().write_unaligned(self.to_be_bytes()) }
            }
        }
    )*};
}

scalar!(u8, u16, i32, u32, u64, f32, f64);

#[cfg(test)]
mod tests {
    use super::*;

    struct Reversed(Vec<u8>);

    impl Reversed {
        fn new(wasm: &[u8]) -> Self {
            Reversed(wasm.iter().rev().copied().collect())
        }

        fn memory(&mut self) -> Memory {
            let len = self.0.len();
            // SAFETY: the buffer outlives every use in these tests.
            unsafe { Memory::new(self.0.as_mut_ptr().add(len), len as u64) }
        }

        fn wasm(&self) -> Vec<u8> {
            self.0.iter().rev().copied().collect()
        }
    }

    fn sample() -> Vec<u8> {
        (0..64u8)
            .map(|i| i.wrapping_mul(37).wrapping_add(11))
            .collect()
    }

    #[test]
    fn values_read_as_the_wasm_module_wrote_them_little_endian() {
        let wasm = sample();
        let mut buf = Reversed::new(&wasm);
        let mem = buf.memory();
        let le = |at: usize, n: usize| -> [u8; 8] {
            let mut b = [0; 8];
            b[..n].copy_from_slice(&wasm[at..at + n]);
            b
        };
        for at in [0usize, 1, 3, 7, 13, 56] {
            let a = at as u32;
            assert_eq!(mem.get::<u8>(a), wasm[at]);
            assert_eq!(
                mem.get::<u16>(a),
                u16::from_le_bytes(le(at, 2)[..2].try_into().unwrap())
            );
            assert_eq!(
                mem.get::<u32>(a),
                u32::from_le_bytes(le(at, 4)[..4].try_into().unwrap())
            );
            assert_eq!(
                mem.get::<i32>(a),
                i32::from_le_bytes(le(at, 4)[..4].try_into().unwrap())
            );
            assert_eq!(mem.get::<u64>(a), u64::from_le_bytes(le(at, 8)));
            assert_eq!(
                mem.get::<f32>(a).to_bits(),
                u32::from_le_bytes(le(at, 4)[..4].try_into().unwrap())
            );
            assert_eq!(mem.get::<f64>(a).to_bits(), u64::from_le_bytes(le(at, 8)));
        }
    }

    #[test]
    fn writes_land_little_endian_in_wasm_order() {
        let mut buf = Reversed::new(&[0; 32]);
        let mem = buf.memory();
        mem.set(1u32, 0x1122_3344u32);
        mem.set(5, -2i32);
        mem.set(9, 1.5f64);
        mem.set(17, 0xA1B2u16);
        mem.set(19, 0x0102_0304_0506_0708u64);
        let wasm = buf.wasm();
        assert_eq!(wasm[1..5], 0x1122_3344u32.to_le_bytes());
        assert_eq!(wasm[5..9], (-2i32).to_le_bytes());
        assert_eq!(wasm[9..17], 1.5f64.to_le_bytes());
        assert_eq!(wasm[17..19], 0xA1B2u16.to_le_bytes());
        assert_eq!(wasm[19..27], 0x0102_0304_0506_0708u64.to_le_bytes());
        assert_eq!(wasm[0], 0);
        assert_eq!(wasm[27..], [0; 5]);
    }

    #[test]
    fn byte_strings_keep_wasm_order_both_ways() {
        let wasm = sample();
        let mut buf = Reversed::new(&wasm);
        let mem = buf.memory();
        assert_eq!(mem.bytes(5, 9).unwrap(), wasm[5..14]);
        assert!(mem.bytes(64, 0).unwrap().is_empty());
        mem.set_bytes(60, b"wasm");
        assert_eq!(&buf.wasm()[60..], b"wasm");
        assert_eq!(buf.wasm()[..60], wasm[..60]);
    }

    #[test]
    fn strings_decode_utf16_with_replacements() {
        let text: Vec<u16> = "a\u{e9}\u{1F600}"
            .encode_utf16()
            .chain([0xD800, u16::from(b'z')])
            .collect();
        let mut wasm = vec![0u8; 3];
        wasm.extend(text.iter().flat_map(|u| u.to_le_bytes()));
        let mut buf = Reversed::new(&wasm);
        let mem = buf.memory();
        assert_eq!(
            mem.utf16(3, text.len() as i32).unwrap(),
            "a\u{e9}\u{1F600}\u{FFFD}z"
        );
        assert_eq!(mem.utf16(3, 0).unwrap(), "");
    }

    #[test]
    fn struct_spans_read_and_write_each_leaf_at_its_offset() {
        let mut wasm = vec![0u8; 3 + 48];
        for (i, (x, id, flag)) in [(1.25f32, 7u64, 1u8), (-3.0, 1 << 40, 0)]
            .into_iter()
            .enumerate()
        {
            let at = 3 + 24 * i;
            wasm[at..at + 4].copy_from_slice(&x.to_le_bytes());
            wasm[at + 8..at + 16].copy_from_slice(&id.to_le_bytes());
            wasm[at + 16] = flag;
        }
        let mut buf = Reversed::new(&wasm);
        let mem = buf.memory();
        let read = mem
            .span(3, 2, 24, |at| {
                (
                    mem.get::<f32>(at),
                    mem.get::<u64>(at + 8),
                    mem.get::<u8>(at + 16),
                )
            })
            .unwrap();
        assert_eq!(read, [(1.25, 7, 1), (-3.0, 1 << 40, 0)]);

        let out = mem.out_span(3, 2, 24, (0f32, 0u64, 0u8)).unwrap();
        assert_eq!(out.len(), 2);
        for (i, v) in read.iter().rev().enumerate() {
            let at = 3 + i as u32 * 24;
            mem.set(at, v.0);
            mem.set(at + 8, v.1);
            mem.set(at + 16, v.2);
        }
        let swapped = buf.wasm();
        assert_eq!(swapped[3..27], wasm[27..51]);
        assert_eq!(swapped[27..51], wasm[3..27]);
    }

    #[test]
    fn ranges_outside_the_memory_are_refused() {
        let mut buf = Reversed::new(&sample());
        let mem = buf.memory();
        assert_eq!(mem.get::<u32>(61), 0);
        mem.set(61, u32::MAX);
        assert_eq!(buf.wasm(), sample());
        assert!(mem.bytes(60, 5).is_none());
        assert!(mem.bytes(0, -1).is_none());
        assert!(mem.utf16(62, 2).is_none());
        assert!(mem.span(8, 8, 8, |at| mem.get::<u64>(at)).is_none());
        assert!(mem.span(0, 8, 8, |at| mem.get::<u64>(at)).is_some());
        assert!(mem.out_span(u32::MAX, 1, 1, 0u8).is_none());
        assert!(mem.out_span(0, -1, 1, 0u8).is_none());
    }

    #[test]
    fn a_null_memory_is_empty_and_never_dereferenced() {
        // SAFETY: a null end is clamped to an empty memory.
        let mem = unsafe { Memory::new(std::ptr::null_mut(), 4096) };
        assert_eq!(mem.size(), 0);
        assert!(mem.contains(0, 0));
        assert!(!mem.contains(0, 1));
        assert_eq!(mem.bytes(0, 0), Some(Vec::new()));
        assert!(mem.bytes(0, 1).is_none());
        mem.set_bytes(0, b"");
        mem.set_bytes(0, b"x");
        assert_eq!(mem.get::<u32>(0), 0);
        assert_eq!(mem.utf16(0, 0).as_deref(), Some(""));
    }

    #[test]
    fn huge_lengths_do_not_overflow_and_sizes_stay_addressable() {
        let mut buf = Reversed::new(&sample());
        let mem = buf.memory();
        assert!(!mem.contains(u32::MAX, u64::MAX));
        assert!(!mem.contains(1, u64::MAX));
        let mut byte = [0u8; 1];
        // SAFETY: only the size is read; nothing is dereferenced through this memory.
        let wide = unsafe { Memory::new(byte.as_mut_ptr().add(1), u64::MAX) };
        assert_eq!(wide.size(), (isize::MAX as u64).min(1 << 32));
    }
}
