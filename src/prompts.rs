//! Journaling prompts for empty new entries.
//!
//! A hardcoded list of 36 prompts, shuffled without repeat until exhausted,
//! then reshuffled. A single `PromptQueue` lives inside `BufferMap` and
//! hands out the next prompt whenever a brand-new empty buffer is opened.
//!
//! Display (`SPEC.md §11`): dim + italic, cleared on the first keystroke.
//! A configurable prompt list is explicitly deferred to v2 (`SPEC.md §15`).

use rand::seq::SliceRandom;
use rand::thread_rng;

/// Hardcoded journaling prompts. See `SPEC.md §11`: 36 entries, chosen at
/// random, surfaced as placeholder text in empty new buffers.
pub const PROMPTS: [&str; 36] = [
    "Why will today matter later?",
    "What's something you want to remember about how today felt?",
    "Who crossed your mind today that you haven't told?",
    "What surprised you — and what did it surprise you into?",
    "Where did your attention go that you didn't plan?",
    "What did you almost say and decide not to?",
    "What were you wrong about, and how did you notice?",
    "What did today cost you, and was it worth it?",
    "What do you want to stop doing?",
    "What do you want to keep doing?",
    "Describe a five-minute moment you'd like to keep.",
    "What's a small thing you handled better than you used to?",
    "Where were you brave today, even a little?",
    "What were you avoiding, and how did that go?",
    "Name one feeling and where you felt it in your body.",
    "What did you learn that you didn't expect to?",
    "What would past-you be glad about?",
    "What would future-you thank you for?",
    "What did you say yes to that you meant to say no to?",
    "What did you say no to that you're proud of?",
    "What's a question you're sitting with?",
    "Who did something kind today — including you?",
    "What felt heavier than it needed to?",
    "What felt lighter than it used to?",
    "Write the day as a single sentence.",
    "Write the day as a weather report.",
    "What's one thing you noticed that most people would miss?",
    "What's something you wanted to read, make, or say?",
    "If today had a soundtrack, what's the first track?",
    "What needed more time than you gave it?",
    "What needed less time than you gave it?",
    "What's something true you wouldn't say out loud?",
    "Where did you show up the way you want to show up?",
    "Where did you not — and what's the gentle next step?",
    "What's one line you could write tomorrow to keep this going?",
    "Leave a note for the you who re-reads this in a year.",
];

/// Shuffled deck of prompts. Each call to `next` yields a different prompt
/// until the deck is exhausted, then it reshuffles and continues. The
/// reshuffle guarantees we don't get a run of "Prompt A, Prompt A" across
/// the boundary.
#[derive(Debug)]
pub struct PromptQueue {
    shuffled: Vec<&'static str>,
    pos: usize,
}

impl PromptQueue {
    pub fn new() -> Self {
        Self {
            shuffled: shuffled(None),
            pos: 0,
        }
    }

    /// Hand out the next prompt. Reshuffles once the deck is exhausted —
    /// if the reshuffle happens to place the same prompt at index 0, we
    /// skip it so there's never a back-to-back repeat.
    /// Hand out the next prompt. Intentionally named `next` to read like the
    /// natural call site even though it's not an `Iterator` impl — the
    /// reshuffle-on-exhaustion semantics don't match `Iterator::next`.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> &'static str {
        if self.pos >= self.shuffled.len() {
            let last = *self.shuffled.last().expect("non-empty");
            self.shuffled = shuffled(Some(last));
            self.pos = 0;
        }
        let p = self.shuffled[self.pos];
        self.pos += 1;
        p
    }
}

impl Default for PromptQueue {
    fn default() -> Self {
        Self::new()
    }
}

/// Produce a shuffled copy of `PROMPTS`. If `avoid_first` is `Some`, we
/// ensure the reshuffle doesn't put that prompt at index 0 — prevents the
/// "last of one deck, first of the next" back-to-back case.
fn shuffled(avoid_first: Option<&'static str>) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = PROMPTS.to_vec();
    let mut rng = thread_rng();
    v.shuffle(&mut rng);
    if let Some(bad) = avoid_first {
        if v.first() == Some(&bad) {
            // Swap with a random other index to keep the shuffle's bias low.
            v.swap(0, 1);
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn prompt_count_is_exactly_thirty_six() {
        assert_eq!(PROMPTS.len(), 36, "SPEC §11 pins the count");
    }

    #[test]
    fn queue_visits_every_prompt_once_per_cycle() {
        let mut q = PromptQueue::new();
        let mut seen: HashSet<&'static str> = HashSet::new();
        for _ in 0..PROMPTS.len() {
            seen.insert(q.next());
        }
        assert_eq!(seen.len(), PROMPTS.len());
    }

    #[test]
    fn queue_does_not_produce_same_prompt_twice_across_boundary() {
        let mut q = PromptQueue::new();
        let mut prev: Option<&'static str> = None;
        for _ in 0..PROMPTS.len() * 3 {
            let p = q.next();
            assert_ne!(prev, Some(p), "back-to-back repeat at boundary");
            prev = Some(p);
        }
    }

    #[test]
    fn queue_reshuffles_after_exhaustion() {
        let mut q = PromptQueue::new();
        let mut all: Vec<&'static str> = (0..PROMPTS.len()).map(|_| q.next()).collect();
        all.sort();
        let mut all2: Vec<&'static str> = (0..PROMPTS.len()).map(|_| q.next()).collect();
        all2.sort();
        // Both cycles should cover the full set.
        let full: Vec<&'static str> = {
            let mut v: Vec<&'static str> = PROMPTS.to_vec();
            v.sort();
            v
        };
        assert_eq!(all, full);
        assert_eq!(all2, full);
    }

    #[test]
    fn every_prompt_is_reasonably_worded() {
        // Sanity-check: no empty or placeholder prompts slipped in.
        for (i, p) in PROMPTS.iter().enumerate() {
            assert!(!p.is_empty(), "prompt {i} is empty");
            assert!(
                p.ends_with('?') || p.ends_with('.'),
                "prompt {i} should end with ? or . — got {p:?}"
            );
        }
    }
}
