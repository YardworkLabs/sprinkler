#[cfg(not(unix))]
pub use ember_pack::blocks::decode;

#[cfg(unix)]
unsafe extern "C" {
    fn e3ds_lz4_decode(
        src: *const u8,
        src_len: usize,
        out: *mut u8,
        out_len: usize,
    ) -> std::ffi::c_int;
}

#[cfg(unix)]
pub fn decode(src: &[u8], out: &mut [u8]) -> Option<()> {
    // SAFETY: the decoder reads `src` and writes `out`, and checks every run against the lengths given here.
    (unsafe { e3ds_lz4_decode(src.as_ptr(), src.len(), out.as_mut_ptr(), out.len()) } != 0)
        .then_some(())
}

#[cfg(all(test, unix))]
mod tests {
    use ember_pack::blocks;

    use super::*;

    struct Random(u32);

    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0 as usize % n
        }

        fn block(&mut self) -> (Vec<u8>, Vec<u8>) {
            let (mut encoded, mut decoded) = (Vec::new(), Vec::new());
            let extend = |encoded: &mut Vec<u8>, n: usize| {
                if n >= 15 {
                    encoded.extend(std::iter::repeat_n(255, (n - 15) / 255));
                    encoded.push(((n - 15) % 255) as u8);
                }
            };
            for left in (0..self.below(60)).rev() {
                let literals = [self.below(4), self.below(40), self.below(600)][self.below(3)]
                    + usize::from(decoded.is_empty());
                let matched = [self.below(8), self.below(40), self.below(700)][self.below(3)];
                encoded.push(
                    (literals.min(15) << 4 | if left == 0 { 0 } else { matched.min(15) }) as u8,
                );
                extend(&mut encoded, literals);
                for _ in 0..literals {
                    let byte = self.below(256) as u8;
                    encoded.push(byte);
                    decoded.push(byte);
                }
                if left == 0 {
                    return (encoded, decoded);
                }
                let near = [2, 9, 40, 4000][self.below(4)];
                let distance = 1 + self.below(decoded.len().min(near));
                encoded.extend((distance as u16).to_le_bytes());
                extend(&mut encoded, matched);
                for _ in 0..matched + 4 {
                    decoded.push(decoded[decoded.len() - distance]);
                }
            }
            (vec![0], decoded)
        }
    }

    fn both(src: &[u8], len: usize) -> Option<Vec<u8>> {
        let mut guarded = vec![0xa5; len + 32];
        let compiled = decode(src, &mut guarded[16..16 + len]);
        assert!(
            guarded[..16]
                .iter()
                .chain(&guarded[16 + len..])
                .all(|&b| b == 0xa5),
            "wrote past the block"
        );
        let mut out = vec![0; len];
        assert_eq!(
            compiled,
            blocks::decode(src, &mut out),
            "both decoders take the same blocks"
        );
        compiled.map(|()| {
            assert_eq!(guarded[16..16 + len], out);
            out
        })
    }

    #[test]
    fn random_blocks_decode_as_the_portable_decoder_has_them() {
        let mut random = Random(0x9e37_79b9);
        for _ in 0..2000 {
            let (encoded, decoded) = random.block();
            assert_eq!(both(&encoded, decoded.len()).as_deref(), Some(&decoded[..]));
        }
    }

    #[test]
    fn truncated_and_corrupt_blocks_are_refused_alike() {
        let mut random = Random(0x2545_f491);
        for _ in 0..2000 {
            let (mut encoded, decoded) = random.block();
            assert_eq!(both(&encoded, decoded.len() + 1), None);
            assert_eq!(
                both(&encoded[..random.below(encoded.len())], decoded.len()),
                None
            );
            if !decoded.is_empty() {
                assert_eq!(both(&encoded, decoded.len() - 1), None);
            }
            for _ in 0..4 {
                let at = random.below(encoded.len());
                encoded[at] ^= 1 << random.below(8);
                both(&encoded, decoded.len());
            }
        }
        for bad in [
            &[][..],
            &[0x10, 1, 0, 0],
            &[0x10, 1, 2, 0],
            &[0xf0, 255],
            &[0x1f, 1, 1, 0, 255],
            &[0xf0],
        ] {
            assert_eq!(both(bad, 64), None);
        }
    }
}
