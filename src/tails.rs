//! last log lines of every running container, docker may delete them after a crash
use std::collections::VecDeque;

use crate::docker::LogLine;

const MAX_LINES: usize = 200;
const MAX_BYTES: usize = 64 * 1024;

#[derive(Default)]
pub struct Tail {
    lines: VecDeque<LogLine>,
    bytes: usize,
}

impl Tail {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, line: LogLine) {
        self.bytes += line.text.len();
        self.lines.push_back(line);
        while self.lines.len() > MAX_LINES || self.bytes > MAX_BYTES {
            let Some(oldest) = self.lines.pop_front() else { break };
            self.bytes -= oldest.text.len();
        }
    }

    pub fn lines(&self) -> Vec<LogLine> {
        self.lines.iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: String) -> LogLine {
        LogLine { at: 1, container: "web".into(), err: false, text, cut: false }
    }

    #[test]
    fn tail_keeps_newest() {
        let mut tail = Tail::new();
        for n in 1..=250 {
            tail.push(line(n.to_string()));
        }
        let kept = tail.lines();
        assert_eq!((kept.len(), kept[0].text.as_str(), kept[199].text.as_str()), (200, "51", "250"));

        let mut tail = Tail::new();
        for n in 0..10 {
            tail.push(line(n.to_string().repeat(16 * 1024)));
        }
        let kept = tail.lines();
        assert!(kept.iter().map(|l| l.text.len()).sum::<usize>() <= 64 * 1024);
        assert!(kept.last().unwrap().text.starts_with('9') && kept.len() >= 3);
    }
}
