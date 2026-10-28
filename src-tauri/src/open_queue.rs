//! Files the OS asked us to open (command line, file association,
//! second instance) before the frontend could receive them.

/// Holds files until the frontend asks for them; afterwards files are
/// passed straight through so the caller can emit them as events.
#[derive(Default)]
pub struct OpenQueue {
    ready: bool,
    pending: Vec<String>,
}

impl OpenQueue {
    /// Queues `path`, or returns it when the frontend is ready to get it as
    /// an event.
    pub fn push(&mut self, path: String) -> Option<String> {
        if self.ready {
            Some(path)
        } else {
            self.pending.push(path);
            None
        }
    }

    /// Hands the queued files to the frontend and marks it ready.
    pub fn take(&mut self) -> Vec<String> {
        self.ready = true;
        std::mem::take(&mut self.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queues_until_frontend_is_ready() {
        let mut queue = OpenQueue::default();
        assert_eq!(queue.push("a.parquet".into()), None);
        assert_eq!(queue.push("b.csv".into()), None);
        assert_eq!(queue.take(), ["a.parquet", "b.csv"]);
        // After the frontend took the queue, files go straight to it.
        assert_eq!(queue.push("c.json".into()), Some("c.json".to_string()));
        assert!(queue.take().is_empty());
    }
}
