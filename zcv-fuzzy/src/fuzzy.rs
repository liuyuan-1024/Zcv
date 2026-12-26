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
    /// 按得分降序返回匹配项下标，同分保留输入顺序。空查询保留所有候选并跳过评分。
    pub fn rank_indices<T>(
        query: &str,
        items: &[T],
        mut score: impl FnMut(&mut Self, &T) -> Option<MatchScore>,
    ) -> Vec<usize> {
        let Some(mut matcher) = Self::new(query) else {
            return (0..items.len()).collect();
        };
        let mut ranked: Vec<_> = items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                score(&mut matcher, item).map(|value| (std::cmp::Reverse(value), index))
            })
            .collect();
        ranked.sort_unstable();
        ranked.into_iter().map(|(_, index)| index).collect()
    }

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
        match_candidate::<false>(
            &self.query,
            &self.raw_query,
            candidate,
            &mut self.previous,
            &mut self.current,
        )
        .map(|(score, _)| score)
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
        match_candidate::<true>(
            &self.query,
            &self.raw_query,
            candidate,
            &mut Vec::new(),
            &mut Vec::new(),
        )
        .map(|(_, positions)| positions)
        .unwrap_or_default()
    }
}

fn match_candidate<const TRACE: bool>(
    query: &[char],
    raw_query: &[char],
    candidate: &str,
    previous: &mut Vec<Option<i64>>,
    current: &mut Vec<Option<i64>>,
) -> Option<(MatchScore, Vec<usize>)> {
    let chars: Vec<char> = candidate.chars().collect();
    let len = chars.len();
    if len < query.len() {
        return None;
    }
    let normalized: Vec<char> = chars.iter().copied().map(lowercase).collect();
    if let Some(start) = normalized
        .windows(query.len())
        .position(|part| part == query)
    {
        let (class, quality) = if len == query.len() {
            (3, 0)
        } else if start == 0 {
            (2, -(len as i64))
        } else {
            (1, -(start as i64) * 4 - len as i64)
        };
        let positions = if TRACE {
            (start..start + query.len()).collect()
        } else {
            Vec::new()
        };
        return Some((
            MatchScore {
                class,
                quality,
                primary_match: false,
            },
            positions,
        ));
    }
    let mut remaining = normalized.iter();
    if !query.iter().all(|wanted| remaining.any(|c| c == wanted)) {
        return None;
    }

    previous.clear();
    previous.resize(len, None);
    current.resize(len, None);

    let mut parents = Vec::new();
    if TRACE {
        parents.resize(query.len() * len, usize::MAX);
    }
    for (query_index, &wanted) in query.iter().enumerate() {
        current.fill(None);
        let mut best_gap: Option<(i64, usize)> = None;
        for (position, &character) in normalized.iter().enumerate() {
            if position >= 2
                && let Some(prev_score) = previous[position - 2]
            {
                let gap_base = gap_base_score(prev_score, position - 2);
                if best_gap.is_none_or(|(best, _)| gap_base > best) {
                    best_gap = Some((gap_base, position - 2));
                }
            }
            if character != wanted {
                continue;
            }
            let bonus = char_bonus(&chars, position, raw_query[query_index]);
            let adjacent = position
                .checked_sub(1)
                .and_then(|prev_pos| previous[prev_pos].map(|score| (score, prev_pos)));
            if let Some((base, parent)) = step_base_score(query_index, position, adjacent, best_gap)
            {
                current[position] = Some(base + bonus);
                if TRACE {
                    parents[query_index * len + position] = parent;
                }
            }
        }
        mem::swap(previous, current);
    }

    let (mut pos, quality) = previous
        .iter()
        .enumerate()
        .filter_map(|(pos, score)| score.map(|s| (pos, s)))
        .max_by_key(|(_, score)| *score)?;
    let mut positions = Vec::new();
    if TRACE {
        positions.resize(query.len(), 0);
        for index in (0..query.len()).rev() {
            positions[index] = pos;
            pos = parents[index * len + pos];
        }
    }
    Some((
        MatchScore {
            class: 0,
            quality: quality - len as i64,
            primary_match: false,
        },
        positions,
    ))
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
