//! 已知候选名称的模糊匹配评分。
use std::mem;

/// 分数越大，匹配质量越高。同一查询的候选可直接按此值降序排列。
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MatchScore {
    class: u8,
    quality: i64,
    primary_match: bool,
}

/// 查询拥有规范化后的字符；评分时复用动态规划缓冲区。
pub struct Matcher {
    query: Vec<char>,
    raw_query: Vec<char>,
    previous: Vec<Option<i64>>,
    current: Vec<Option<i64>>,
}

impl Matcher {
    /// 空白查询由列表所有者决定如何展示，不作为模糊匹配条件。
    pub fn new(query: &str) -> Option<Self> {
        let query = query.trim();
        if query.is_empty() {
            return None;
        }
        let raw_query: Vec<char> = query.chars().collect();
        Some(Self {
            query: raw_query.iter().copied().map(lowercase).collect(),
            raw_query,
            previous: Vec::new(),
            current: Vec::new(),
        })
    }

    /// 返回最佳有序子序列的分数；候选不含全部查询字符时返回 `None`。
    pub fn score(&mut self, candidate: &str) -> Option<MatchScore> {
        let chars: Vec<char> = candidate.chars().collect();
        let len = chars.len();
        if len < self.query.len() {
            return None;
        }
        let normalized: Vec<char> = chars.iter().copied().map(lowercase).collect();
        let query = &self.query;
        if normalized == *query {
            return Some(MatchScore {
                class: 3,
                quality: 0,
                primary_match: false,
            });
        }
        if normalized.starts_with(query) {
            return Some(MatchScore {
                class: 2,
                quality: -(len as i64),
                primary_match: false,
            });
        }
        if let Some(position) = normalized
            .windows(query.len())
            .position(|part| part == query)
        {
            return Some(MatchScore {
                class: 1,
                quality: -(position as i64) * 4 - len as i64,
                primary_match: false,
            });
        }
        let mut remaining = query.iter();
        let mut next = remaining.next();
        for character in &normalized {
            if next == Some(character) {
                next = remaining.next();
            }
        }
        if next.is_some() {
            return None;
        }

        self.previous.clear();
        self.previous.resize(len, None);
        self.current.clear();
        self.current.resize(len, None);

        for (query_index, &wanted) in query.iter().enumerate() {
            self.current.fill(None);
            let mut best_gap = None;
            for (position, &character) in normalized.iter().enumerate() {
                if position >= 2
                    && let Some(previous) = self.previous[position - 2]
                {
                    let gap_base = gap_base_score(previous, position - 2);
                    best_gap = Some(best_gap.map_or(gap_base, |best: i64| best.max(gap_base)));
                }
                if character != wanted {
                    continue;
                }
                let bonus = char_bonus(&chars, position, self.raw_query[query_index]);
                let adjacent = position
                    .checked_sub(1)
                    .and_then(|previous_position| self.previous[previous_position]);
                let base = step_base_score(
                    query_index,
                    position,
                    adjacent.map(|score| (score, 0)),
                    best_gap.map(|score| (score, 0)),
                );
                self.current[position] = base.map(|(score, _)| score + bonus);
            }
            mem::swap(&mut self.previous, &mut self.current);
        }

        self.previous
            .iter()
            .flatten()
            .max()
            .copied()
            .map(|quality| MatchScore {
                class: 0,
                quality: quality - len as i64,
                primary_match: false,
            })
    }

    /// 对主要名称与补充名称采用同一评分；基础分相同时优先主要名称命中。
    pub fn score_fields(&mut self, primary: &str, secondary: &str) -> Option<MatchScore> {
        let primary = self.score(primary).map(|mut score| {
            score.primary_match = true;
            score
        });
        primary.max(self.score(secondary))
    }

    /// 返回最佳匹配的字符索引（按升序排列）；未命中时返回空向量。
    ///
    /// 仅在渲染可见候选项时按需调用，避免在全量排序路径中产生回溯分配。
    pub fn match_positions(&self, candidate: &str) -> Vec<usize> {
        let chars: Vec<char> = candidate.chars().collect();
        let len = chars.len();
        let query = &self.query;
        if len < query.len() {
            return Vec::new();
        }
        let normalized: Vec<char> = chars.iter().copied().map(lowercase).collect();
        if normalized == *query || normalized.starts_with(query) {
            return (0..query.len()).collect();
        }
        if let Some(position) = normalized
            .windows(query.len())
            .position(|part| part == query)
        {
            return (position..position + query.len()).collect();
        }

        let query_len = query.len();
        let mut previous = vec![None::<i64>; len];
        let mut current = vec![None::<i64>; len];
        let mut parents = vec![vec![usize::MAX; len]; query_len];

        for (query_index, &wanted) in query.iter().enumerate() {
            current.fill(None);
            let mut best_gap: Option<(i64, usize)> = None;
            for position in 0..len {
                if position >= 2
                    && let Some(prev_score) = previous[position - 2]
                {
                    let gap_base = gap_base_score(prev_score, position - 2);
                    if best_gap.is_none_or(|(best, _)| gap_base > best) {
                        best_gap = Some((gap_base, position - 2));
                    }
                }
                if normalized[position] != wanted {
                    continue;
                }
                let bonus = char_bonus(&chars, position, self.raw_query[query_index]);
                let adjacent = position
                    .checked_sub(1)
                    .and_then(|prev_pos| previous[prev_pos].map(|score| (score, prev_pos)));
                if let Some((base, parent)) =
                    step_base_score(query_index, position, adjacent, best_gap)
                {
                    current[position] = Some(base + bonus);
                    parents[query_index][position] = parent;
                }
            }
            mem::swap(&mut previous, &mut current);
        }

        let Some((mut pos, _)) = previous
            .iter()
            .enumerate()
            .filter_map(|(pos, score)| score.map(|s| (pos, s)))
            .max_by_key(|(_, score)| *score)
        else {
            return Vec::new();
        };

        let mut positions = vec![0usize; query_len];
        for query_index in (0..query_len).rev() {
            positions[query_index] = pos;
            pos = parents[query_index][pos];
        }
        positions
    }
}

fn gap_base_score(previous: i64, previous_position: usize) -> i64 {
    previous + previous_position as i64
}

fn step_base_score(
    query_index: usize,
    position: usize,
    adjacent: Option<(i64, usize)>,
    best_gap: Option<(i64, usize)>,
) -> Option<(i64, usize)> {
    if query_index == 0 {
        return Some((-(position as i64) * 2, usize::MAX));
    }
    let adjacent = adjacent.map(|(score, prev_pos)| (score + 8, prev_pos));
    let separated = best_gap.map(|(score, prev_pos)| (score - position as i64 + 1, prev_pos));
    match (adjacent, separated) {
        (Some(left), Some(right)) => {
            if left.0 >= right.0 {
                Some(left)
            } else {
                Some(right)
            }
        }
        (left, right) => left.or(right),
    }
}

fn char_bonus(chars: &[char], position: usize, raw_query_char: char) -> i64 {
    let boundary = position == 0
        || matches!(chars[position - 1], '/' | '\\' | '_' | '-' | '.' | ' ')
        || (chars[position].is_uppercase() && chars[position - 1].is_lowercase());
    let case_bonus = i64::from(raw_query_char == chars[position]);
    10 + if boundary { 12 } else { 0 } + case_bonus
}

fn lowercase(character: char) -> char {
    character.to_lowercase().next().unwrap_or(character)
}

#[cfg(test)]
#[path = "tests/matcher_tests.rs"]
mod tests;
