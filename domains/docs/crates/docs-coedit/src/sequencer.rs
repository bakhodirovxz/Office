//! The server's ordering rule (`steps.md` section 3) as a reference implementation: the in-process server of the tests and
//! the fuzz, and the specification stream B's room task follows. It never parses a payload.

/// One accepted group.
#[derive(Debug, Clone)]
pub struct LogEntry {
    pub client: u32,
    pub cseq: u64,
    pub payload: Vec<u8>,
}

/// The answer to a submission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// Appended at `seq` (relay it to the others, ack it to the sender).
    Accepted { seq: u64 },
    /// `(client, cseq)` is already in the log at `seq` (a resend after a reconnect): ack it again, append nothing.
    Duplicate { seq: u64 },
    /// Stale: an entry of another client is after `base`. The sender rebases and sends again.
    Rejected { head: u64 },
    /// `prev` is not the sender's last group in the log (an earlier group of the same batch was not taken): refused
    /// (`out_of_order`), so a client's groups never enter the log out of their order.
    OutOfOrder,
}

#[derive(Debug, Default, Clone)]
pub struct Sequencer {
    /// `log[i]` has seq `i + 1`.
    pub log: Vec<LogEntry>,
}

impl Sequencer {
    pub fn head(&self) -> u64 {
        self.log.len() as u64
    }

    /// The rule: accepted iff `prev` is the sender's last group in the log and every entry after `base` was submitted by
    /// `client`.
    pub fn submit(&mut self, client: u32, cseq: u64, base: u64, prev: u64, payload: Vec<u8>) -> Reply {
        if let Some(i) = self.log.iter().rposition(|e| e.client == client && e.cseq == cseq) {
            return Reply::Duplicate { seq: i as u64 + 1 };
        }
        let last = self.log.iter().rev().find(|e| e.client == client).map_or(0, |e| e.cseq);
        if prev != last {
            return Reply::OutOfOrder;
        }
        let from = (base as usize).min(self.log.len());
        if base > self.head() || self.log[from..].iter().any(|e| e.client != client) {
            return Reply::Rejected { head: self.head() };
        }
        self.log.push(LogEntry { client, cseq, payload });
        Reply::Accepted { seq: self.head() }
    }

    /// Entries after `seq` (for `hello` and for relaying), with their seq.
    pub fn tail(&self, seq: u64) -> impl Iterator<Item = (u64, &LogEntry)> {
        self.log.iter().enumerate().skip(seq as usize).map(|(i, e)| (i as u64 + 1, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_entries_do_not_make_a_submission_stale() {
        let mut s = Sequencer::default();
        assert_eq!(s.submit(1, 1, 0, 0, b"a".to_vec()), Reply::Accepted { seq: 1 });
        // the same client pipelines a second group on the same base
        assert_eq!(s.submit(1, 2, 0, 1, b"b".to_vec()), Reply::Accepted { seq: 2 });
        // another client based before those is stale
        assert_eq!(s.submit(2, 1, 0, 0, b"c".to_vec()), Reply::Rejected { head: 2 });
        assert_eq!(s.submit(2, 1, 2, 0, b"c".to_vec()), Reply::Accepted { seq: 3 });
        // client 1's next group based on 2 is now stale (client 2's entry is after it)
        assert_eq!(s.submit(1, 3, 2, 2, b"d".to_vec()), Reply::Rejected { head: 3 });
        // a resend of an accepted group is acked, not appended
        assert_eq!(s.submit(1, 2, 0, 1, b"b".to_vec()), Reply::Duplicate { seq: 2 });
        assert_eq!(s.head(), 3);
        // a base past the head is refused
        assert_eq!(s.submit(3, 1, 9, 0, b"e".to_vec()), Reply::Rejected { head: 3 });
        // a group whose predecessor was not taken is refused, even on the current head
        assert_eq!(s.submit(1, 5, 3, 4, b"f".to_vec()), Reply::OutOfOrder);
        assert_eq!(s.submit(1, 4, 3, 2, b"f".to_vec()), Reply::Accepted { seq: 4 });
    }
}
