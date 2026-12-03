//! Cancellation-safe framing with a finite retained request buffer.
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

pub(crate) const MAX_REQUEST_BYTES: usize = 192 * 1024 * 1024;

#[derive(Debug, PartialEq)]
pub(crate) enum Line {
    Text(String),
    TooLarge,
    InvalidUtf8,
}

impl Line {
    pub(crate) fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }
}

pub(crate) struct BoundedLines<R> {
    input: R,
    bytes: Vec<u8>,
    limit: usize,
    oversized: bool,
}

impl<R: AsyncBufRead + Unpin> BoundedLines<R> {
    pub(crate) fn new(input: R, limit: usize) -> Self {
        Self {
            input,
            bytes: Vec::new(),
            limit,
            oversized: false,
        }
    }

    fn finish(&mut self) -> Line {
        let bytes = std::mem::take(&mut self.bytes);
        if std::mem::take(&mut self.oversized) {
            return Line::TooLarge;
        }
        match String::from_utf8(bytes) {
            Ok(text) => Line::Text(text),
            Err(_) => Line::InvalidUtf8,
        }
    }

    pub(crate) async fn next_line(&mut self) -> std::io::Result<Option<Line>> {
        loop {
            let chunk = self.input.fill_buf().await?;
            if chunk.is_empty() {
                return Ok((self.oversized || !self.bytes.is_empty()).then(|| self.finish()));
            }
            let newline = chunk.iter().position(|byte| *byte == b'\n');
            let count = newline.unwrap_or(chunk.len());
            let needed = self.bytes.len().saturating_add(count);
            if !self.oversized && needed <= self.limit {
                self.bytes.reserve_exact(count);
                self.bytes.extend_from_slice(&chunk[..count]);
            } else {
                self.oversized = true;
                self.bytes.clear();
            }
            self.input.consume(count + usize::from(newline.is_some()));
            if newline.is_some() {
                return Ok(Some(self.finish()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncWriteExt, BufReader};

    #[tokio::test]
    async fn bounds_apply_across_chunks_and_recover_at_next_line() {
        let source = b"12345678\n1234567890123456789\nok\n\xff\nlast";
        let mut lines = BoundedLines::new(BufReader::with_capacity(3, &source[..]), 8);
        assert_eq!(
            lines.next_line().await.unwrap(),
            Some(Line::Text("12345678".into()))
        );
        assert_eq!(lines.next_line().await.unwrap(), Some(Line::TooLarge));
        assert_eq!(
            lines.next_line().await.unwrap(),
            Some(Line::Text("ok".into()))
        );
        assert_eq!(lines.next_line().await.unwrap(), Some(Line::InvalidUtf8));
        assert_eq!(
            lines.next_line().await.unwrap(),
            Some(Line::Text("last".into()))
        );
        assert_eq!(lines.next_line().await.unwrap(), None);
        let mut lines = BoundedLines::new(&b"12345"[..], 4);
        assert_eq!(lines.next_line().await.unwrap(), Some(Line::TooLarge));
        assert_eq!(lines.next_line().await.unwrap(), None);
    }

    #[tokio::test]
    async fn zero_limit_accepts_empty_frames_and_discards_nonempty_eof_once() {
        let source = b"\nabc\nlast";
        let mut lines = BoundedLines::new(BufReader::with_capacity(1, &source[..]), 0);
        assert_eq!(
            lines.next_line().await.unwrap(),
            Some(Line::Text(String::new()))
        );
        assert_eq!(lines.next_line().await.unwrap(), Some(Line::TooLarge));
        assert_eq!(lines.next_line().await.unwrap(), Some(Line::TooLarge));
        assert_eq!(lines.next_line().await.unwrap(), None);
        assert_eq!(lines.next_line().await.unwrap(), None);
        assert!(lines.bytes.is_empty());
        assert_eq!(lines.bytes.capacity(), 0);
    }

    #[tokio::test]
    async fn canceled_read_preserves_partial_line_and_overflow_state() {
        let (reader, mut writer) = tokio::io::duplex(16);
        let mut lines = BoundedLines::new(BufReader::with_capacity(2, reader), 4);
        writer.write_all(b"ab").await.unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), lines.next_line())
                .await
                .is_err()
        );
        writer.write_all(b"cd\n").await.unwrap();
        assert_eq!(
            lines.next_line().await.unwrap(),
            Some(Line::Text("abcd".into()))
        );
        writer.write_all(b"12345").await.unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), lines.next_line())
                .await
                .is_err()
        );
        assert!(lines.bytes.capacity() <= 4);
        writer.write_all(b"678\n\n").await.unwrap();
        assert_eq!(lines.next_line().await.unwrap(), Some(Line::TooLarge));
        assert_eq!(
            lines.next_line().await.unwrap(),
            Some(Line::Text(String::new()))
        );
        drop(writer);
        assert_eq!(lines.next_line().await.unwrap(), None);
    }
}
