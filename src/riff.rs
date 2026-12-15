//! Minimal, forgiving RIFF reading and writing.

pub struct Chunk<'a> {
    pub id: [u8; 4],
    pub data: &'a [u8],
}

impl<'a> Chunk<'a> {
    /// For `LIST` (and `RIFF`) chunks: the list type and the chunks inside.
    pub fn list(&self) -> Option<([u8; 4], Chunks<'a>)> {
        let kind = self.data.get(..4)?.try_into().ok()?;
        Some((kind, chunks(&self.data[4..])))
    }
}

pub struct Chunks<'a> {
    rest: &'a [u8],
}

/// Iterate over the chunks in `data`. A chunk that claims to be longer than
/// the data is cut short instead of being an error, as truncated files are
/// common and mostly still usable.
pub fn chunks(data: &[u8]) -> Chunks<'_> {
    Chunks { rest: data }
}

impl<'a> Iterator for Chunks<'a> {
    type Item = Chunk<'a>;

    fn next(&mut self) -> Option<Chunk<'a>> {
        if self.rest.len() < 8 {
            return None;
        }
        let id = [self.rest[0], self.rest[1], self.rest[2], self.rest[3]];
        let size = u32_at(self.rest, 4) as usize;
        let body = &self.rest[8..];
        let size = size.min(body.len());
        let data = &body[..size];
        // Chunks are padded to an even size.
        let advance = (size + (size & 1)).min(body.len());
        self.rest = &body[advance..];
        Some(Chunk { id, data })
    }
}

pub fn u16_at(data: &[u8], at: usize) -> u16 {
    match data.get(at..at + 2) {
        Some(b) => u16::from_le_bytes([b[0], b[1]]),
        None => 0,
    }
}

pub fn u32_at(data: &[u8], at: usize) -> u32 {
    match data.get(at..at + 4) {
        Some(b) => u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        None => 0,
    }
}

/// Append a chunk (header, data and padding byte) to `out`.
pub fn write_chunk(out: &mut Vec<u8>, id: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(id);
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
}

/// Append a `LIST` chunk of the given type.
pub fn write_list(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(b"LIST");
    out.extend_from_slice(&((body.len() + 4) as u32).to_le_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    if body.len() % 2 == 1 {
        out.push(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_truncation() {
        let mut out = Vec::new();
        write_chunk(&mut out, b"abcd", &[1, 2, 3]);
        write_chunk(&mut out, b"efgh", &[4, 5]);
        let found: Vec<_> = chunks(&out).map(|c| (c.id, c.data.to_vec())).collect();
        assert_eq!(
            found,
            vec![(*b"abcd", vec![1, 2, 3]), (*b"efgh", vec![4, 5])]
        );

        // A truncated final chunk is cut short, not dropped.
        let truncated = &out[..out.len() - 1];
        let found: Vec<_> = chunks(truncated).map(|c| c.data.to_vec()).collect();
        assert_eq!(found, vec![vec![1, 2, 3], vec![4]]);
    }
}
