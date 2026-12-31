//! Bounded SSE framing shared by both transports. Keep events, including
//! split UTF-8 code points, independent of the HTTP read boundaries.
use super::*;
use std::io::BufRead;

const MAX_WIRE: u64 = 16 * 1024 * 1024;

pub(super) struct Events<R> {
    input: std::io::Take<R>,
    line: String,
    data: String,
    pub(super) done: bool,
}

impl<R: BufRead> Events<R> {
    pub(super) fn new(input: R) -> Self {
        Self {
            input: input.take(MAX_WIRE + 1),
            line: String::new(),
            data: String::new(),
            done: false,
        }
    }

    pub(super) fn next(&mut self, cancel: &AtomicBool) -> Result<Option<Value>> {
        self.data.clear();
        loop {
            check(cancel)?;
            self.line.clear();
            let n = self
                .input
                .read_line(&mut self.line)
                .context("Interrupted AI stream.")?;
            check(cancel)?;
            ensure!(self.input.limit() > 0, "AI stream exceeds 16 MiB.");
            let line = self.line.trim_end_matches(['\r', '\n']);
            if let Some(part) = line.strip_prefix("data:") {
                self.data.push_str(part.trim_start());
                self.data.push('\n');
                ensure!(
                    self.data.len() <= MAX_OUTPUT,
                    "AI stream event is too large."
                );
            } else if line.is_empty() && !self.data.is_empty() {
                if self.data.trim() == "[DONE]" {
                    self.done = true;
                    return Ok(None);
                }
                return serde_json::from_str(&self.data)
                    .context("Invalid AI stream event.")
                    .map(Some);
            } else if n == 0 {
                return Ok(None);
            }
        }
    }
}
