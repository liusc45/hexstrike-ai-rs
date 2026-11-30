use std::collections::VecDeque;

const HEAD: usize = 512 * 1024;
const TAIL: usize = 512 * 1024;

#[derive(Default)]
pub struct Capped {
    head: Vec<u8>,
    tail: VecDeque<u8>,
    total: usize,
}

impl Capped {
    pub fn push(&mut self, chunk: &[u8]) {
        self.total += chunk.len();
        let head_room = HEAD.saturating_sub(self.head.len());
        let split = head_room.min(chunk.len());
        self.head.extend_from_slice(&chunk[..split]);
        let rest = &chunk[split..];
        if rest.is_empty() {
            return;
        }
        if rest.len() >= TAIL {
            self.tail.clear();
            self.tail.extend(&rest[rest.len() - TAIL..]);
        } else {
            let overflow = (self.tail.len() + rest.len()).saturating_sub(TAIL);
            if overflow > 0 {
                self.tail.drain(..overflow);
            }
            self.tail.extend(rest);
        }
    }

    pub fn total(&self) -> usize {
        self.total
    }

    pub fn truncated(&self) -> bool {
        self.total > HEAD + TAIL
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = self.head.clone();
        if self.truncated() {
            let elided = self.total - HEAD - TAIL;
            out.extend_from_slice(format!("\n[... {elided} bytes elided ...]\n").as_bytes());
        }
        out.extend(self.tail.iter());
        out
    }

    pub fn to_string_lossy(&self) -> String {
        String::from_utf8_lossy(&self.to_bytes()).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_all(c: &mut Capped, data: &[u8]) {
        for chunk in data.chunks(4096) {
            c.push(chunk);
        }
    }

    #[test]
    fn keeps_small_output_intact() {
        let mut c = Capped::default();
        push_all(&mut c, b"hello");
        assert_eq!(c.to_bytes(), b"hello");
        assert!(!c.truncated());
    }

    #[test]
    fn everything_below_the_cap_is_kept_including_the_tail() {
        let data: Vec<u8> = (0..=255u8).cycle().take(HEAD + 4096).collect();
        let mut c = Capped::default();
        push_all(&mut c, &data);
        assert!(!c.truncated());
        assert_eq!(c.to_bytes(), data);
    }

    #[test]
    fn the_cap_boundary_is_exact() {
        for size in [
            HEAD,
            HEAD + 1,
            HEAD + TAIL - 1,
            HEAD + TAIL,
            HEAD + TAIL + 1,
        ] {
            let data: Vec<u8> = (0..=255u8).cycle().take(size).collect();
            let mut c = Capped::default();
            push_all(&mut c, &data);
            assert_eq!(c.truncated(), size > HEAD + TAIL, "size {size}");
            if size <= HEAD + TAIL {
                assert_eq!(c.to_bytes(), data, "size {size}");
            } else {
                let mut expected = data[..HEAD].to_vec();
                expected.extend_from_slice(b"\n[... 1 bytes elided ...]\n");
                expected.extend_from_slice(&data[size - TAIL..]);
                assert_eq!(c.to_bytes(), expected, "size {size}");
            }
        }
    }

    #[test]
    fn keeps_head_and_tail_with_marker() {
        let data: Vec<u8> = (0..=255u8).cycle().take(3 * 1024 * 1024).collect();
        let mut c = Capped::default();
        push_all(&mut c, &data);
        let out = c.to_bytes();
        assert!(c.truncated());
        assert_eq!(c.total(), data.len());
        assert!(out.starts_with(&data[..4096]));
        assert!(out.ends_with(&data[data.len() - 4096..]));
        assert!(String::from_utf8_lossy(&out).contains("bytes elided"));
    }

    #[test]
    fn tail_is_exactly_last_bytes() {
        let data: Vec<u8> = (0..200u8).cycle().take(HEAD + TAIL + 10).collect();
        let mut c = Capped::default();
        push_all(&mut c, &data);
        let out = c.to_bytes();
        assert!(out.ends_with(&data[data.len() - TAIL..]));
    }
}
