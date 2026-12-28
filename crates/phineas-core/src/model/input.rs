//! How the tokens of one run are arranged.

use std::ops::Range;

/// The tokens of one run: a single prompt, or several prompts packed together
/// because they start with the same tokens.
///
/// In a packed run each prompt gives the same result as it would alone. Every
/// token keeps the position it has in its own prompt, and it can attend to the
/// shared start and to its own ending, but never to another prompt's ending.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    ids: Vec<u32>,
    positions: Vec<usize>,
    /// Which ending each token belongs to, or `None` for the shared start.
    endings: Vec<Option<usize>>,
    /// The rows of each ending.
    rows: Vec<Range<usize>>,
}

impl Input {
    /// One prompt.
    pub fn single(ids: &[u32]) -> Self {
        Self::packed(ids, &[])
    }

    /// Several prompts, each made of `shared` followed by one of `endings`.
    pub fn packed(shared: &[u32], endings: &[Vec<u32>]) -> Self {
        let mut input = Self {
            ids: shared.to_vec(),
            positions: (0..shared.len()).collect(),
            endings: vec![None; shared.len()],
            rows: Vec::with_capacity(endings.len()),
        };
        for (i, ending) in endings.iter().enumerate() {
            let start = input.ids.len();
            input.ids.extend(ending);
            input
                .positions
                .extend(shared.len()..shared.len() + ending.len());
            input.endings.extend(vec![Some(i); ending.len()]);
            input.rows.push(start..input.ids.len());
        }
        input
    }

    /// The token ids, one for each row of the run.
    pub fn ids(&self) -> &[u32] {
        &self.ids
    }

    /// The position of each row in its own prompt.
    pub fn positions(&self) -> &[usize] {
        &self.positions
    }

    /// The rows of each ending, in the order they were given.
    pub fn endings(&self) -> &[Range<usize>] {
        &self.rows
    }

    /// Whether the token in row `from` may look at the token in row `to`.
    pub(super) fn may_attend(&self, from: usize, to: usize) -> bool {
        to <= from && (self.endings[to].is_none() || self.endings[to] == self.endings[from])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_prompts_keep_their_own_positions_and_cannot_see_each_other() {
        let input = Input::packed(&[7, 8], &[vec![1, 2], vec![3]]);
        assert_eq!(input.ids(), [7, 8, 1, 2, 3]);
        assert_eq!(input.positions(), [0, 1, 2, 3, 2]);
        assert_eq!(input.endings(), [2..4, 4..5]);
        let seen =
            |from| -> Vec<usize> { (0..5).filter(|&to| input.may_attend(from, to)).collect() };
        assert_eq!(seen(0), [0]);
        assert_eq!(seen(1), [0, 1]);
        assert_eq!(seen(2), [0, 1, 2]);
        assert_eq!(seen(3), [0, 1, 2, 3]);
        assert_eq!(seen(4), [0, 1, 4]);
    }

    #[test]
    fn a_single_prompt_is_causal() {
        let input = Input::single(&[4, 5, 6]);
        assert_eq!(input.positions(), [0, 1, 2]);
        assert!(input.endings().is_empty());
        for (from, to) in (0..3).flat_map(|from| (0..3).map(move |to| (from, to))) {
            assert_eq!(input.may_attend(from, to), to <= from);
        }
    }
}
