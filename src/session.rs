//! 播放会话：队列快照、播放顺序、随机与循环的前进规则。

use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};

/// 播放模式：顺序播放（列表播完即停）、单曲循环、随机、歌单重复。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PlayMode {
    #[default]
    Sequential,
    RepeatOne,
    Shuffle,
    RepeatAll,
}

impl PlayMode {
    pub const ALL: [PlayMode; 4] = [PlayMode::Sequential, PlayMode::RepeatOne, PlayMode::Shuffle, PlayMode::RepeatAll];

    pub fn label(self) -> &'static str {
        use crate::i18n::{Key, tr};
        match self {
            PlayMode::Sequential => tr(Key::ModeSequential),
            PlayMode::RepeatOne => tr(Key::ModeRepeatOne),
            PlayMode::Shuffle => tr(Key::ModeShuffle),
            PlayMode::RepeatAll => tr(Key::ModeRepeatAll),
        }
    }

    pub fn from_flags(repeat: Repeat, shuffle: bool) -> PlayMode {
        if shuffle {
            PlayMode::Shuffle
        } else {
            match repeat {
                Repeat::Off => PlayMode::Sequential,
                Repeat::One => PlayMode::RepeatOne,
                Repeat::All => PlayMode::RepeatAll,
            }
        }
    }

    pub fn flags(self) -> (Repeat, bool) {
        match self {
            PlayMode::Sequential => (Repeat::Off, false),
            PlayMode::RepeatOne => (Repeat::One, false),
            PlayMode::Shuffle => (Repeat::All, true),
            PlayMode::RepeatAll => (Repeat::All, false),
        }
    }

    pub fn next(self) -> PlayMode {
        match self {
            PlayMode::Sequential => PlayMode::RepeatOne,
            PlayMode::RepeatOne => PlayMode::Shuffle,
            PlayMode::Shuffle => PlayMode::RepeatAll,
            PlayMode::RepeatAll => PlayMode::Sequential,
        }
    }
}

/// 播放循环模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

/// 持久化的播放会话形状。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Session {
    pub playlist_id: Option<i64>,
    #[serde(default)]
    pub browse_playlist_id: Option<i64>,
    pub queue: Vec<i64>,
    pub cursor: usize,
    pub play_order: Vec<usize>,
    pub position_ms: u64,
    pub volume: u8,
    pub muted: bool,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub was_playing: bool,
}

/// 前进逻辑给出的下一步。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advance {
    /// 播放 `current`，预载下一首 `next`。
    Play { current: i64, next: Option<i64> },
    /// 单曲循环：重播 `current`。
    Restart { current: i64 },
    /// 队列结束或无可播放曲目。
    Stop,
}

/// 一次播放会话的运行时状态机。
#[derive(Debug, Clone)]
pub struct PlaySession {
    /// 队列快照：开始播放时取的曲目顺序。
    pub queue: Vec<i64>,
    /// `cursor` 在 `play_order` 中的下标。
    pub cursor: usize,
    /// 队列下标的排列。
    pub play_order: Vec<usize>,
    pub shuffle: bool,
    pub repeat: Repeat,
}

impl PlaySession {
    /// 从队列快照与起始下标开始一次播放会话。队列为空返回 `None`。
    pub fn new<R: rand::Rng>(
        queue: Vec<i64>,
        start_index: usize,
        shuffle: bool,
        repeat: Repeat,
        rng: &mut R,
    ) -> Option<PlaySession> {
        if queue.is_empty() {
            return None;
        }
        let start_index = start_index.min(queue.len() - 1);
        let mut session = PlaySession {
            queue,
            cursor: start_index,
            play_order: Vec::new(),
            shuffle,
            repeat,
        };
        session.play_order = if shuffle {
            session.shuffled_order(start_index, rng)
        } else {
            (0..session.queue.len()).collect()
        };
        if shuffle {
            session.cursor = 0;
        } else {
            session.cursor = start_index;
        }
        Some(session)
    }

    /// 随机排列，当前曲目排在最前，并避免紧接着重复同一首。
    fn shuffled_order<R: rand::Rng>(&self, current: usize, rng: &mut R) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.queue.len()).collect();
        order.shuffle(rng);
        if let Some(pos) = order.iter().position(|&i| i == current) {
            order.swap(0, pos);
        }
        if order.len() > 1 && order[0] == order[1] {
            order.swap(0, 1);
        }
        order
    }

    /// 当前曲目。
    pub fn current(&self) -> Option<i64> {
        self.play_order.get(self.cursor).map(|&i| self.queue[i])
    }

    /// 当前曲目在队列中的下标。
    pub fn current_index(&self) -> Option<usize> {
        self.play_order.get(self.cursor).copied()
    }

    /// 预载的下一首（仅顺序指针意义，不受随机重洗影响）。
    pub fn next_track(&self) -> Option<i64> {
        self.play_order.get(self.cursor + 1).map(|&i| self.queue[i])
    }

    /// 下一首在 `play_order` 中的下标，考虑循环模式。
    fn next_pos(&self) -> Option<usize> {
        if self.cursor + 1 < self.play_order.len() {
            Some(self.cursor + 1)
        } else if self.repeat == Repeat::All && self.play_order.len() > 1 {
            Some(0)
        } else {
            None
        }
    }

    /// 自然播完当前曲目后的前进。
    pub fn on_natural_end<R: rand::Rng>(&mut self, rng: &mut R) -> Advance {
        if self.repeat == Repeat::One {
            return Advance::Restart { current: self.current().unwrap_or_default() };
        }
        self.step_forward(true, rng)
    }

    /// 手动「下一首」。
    pub fn manual_next<R: rand::Rng>(&mut self, rng: &mut R) -> Advance {
        self.step_forward(false, rng)
    }

    /// 手动「上一首」：回退一格，到下界时按循环模式跳回末尾；关闭时停在本曲。
    pub fn manual_prev(&mut self) -> Advance {
        if self.cursor > 0 {
            self.cursor -= 1;
        } else if self.repeat == Repeat::All {
            self.cursor = self.play_order.len() - 1;
        }
        let Some(current) = self.current() else {
            return Advance::Stop;
        };
        Advance::Play { current, next: self.next_track() }
    }

    /// 当前曲目播放失败时跳过它继续前进。
    pub fn advance_after_failure<R: rand::Rng>(&mut self, rng: &mut R) -> Advance {
        self.step_forward(false, rng)
    }

    fn step_forward<R: rand::Rng>(&mut self, _natural: bool, rng: &mut R) -> Advance {
        let Some(next_pos) = self.next_pos() else {
            return Advance::Stop;
        };
        // 列表循环回到开头且随机开启时，重新洗牌开始新一轮。
        if next_pos == 0 && self.cursor + 1 >= self.play_order.len() && self.shuffle {
            let current_index = self.play_order[self.cursor];
            let mut order: Vec<usize> = (0..self.queue.len()).collect();
            order.shuffle(rng);
            // 避免新一轮的首曲与上一轮最后一首相同
            if order.len() > 1 && order[0] == current_index {
                order.swap(0, 1);
            }
            self.play_order = order;
            self.cursor = 0;
        } else {
            self.cursor = next_pos;
        }
        let Some(current) = self.current() else {
            return Advance::Stop;
        };
        Advance::Play { current, next: self.next_track() }
    }

    /// 切换随机模式：打开时重洗并保持当前曲目，关闭时恢复顺序。
    pub fn toggle_shuffle<R: rand::Rng>(&mut self, rng: &mut R) {
        let current = self.current_index().unwrap_or(0);
        self.shuffle = !self.shuffle;
        if self.shuffle {
            self.play_order = self.shuffled_order(current, rng);
            self.cursor = 0;
        } else {
            self.play_order = (0..self.queue.len()).collect();
            self.cursor = current;
        }
    }

    /// 切换循环模式。
    pub fn cycle_repeat(&mut self) {
        self.repeat = match self.repeat {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        };
    }

    /// 设置融合播放模式（同步 repeat 与 shuffle，切换随机开关时保持当前曲目并重建顺序）。
    pub fn set_play_mode<R: rand::Rng>(&mut self, mode: PlayMode, rng: &mut R) {
        let (repeat, shuffle) = mode.flags();
        self.repeat = repeat;
        if self.shuffle != shuffle {
            self.toggle_shuffle(rng);
        }
        self.shuffle = shuffle;
    }

    /// 「下一首播放」：把曲目插到当前游标之后的下一个播放位置。
    pub fn insert_after_current(&mut self, track_id: i64) {
        let new_idx = self.queue.len();
        self.queue.push(track_id);
        let at = (self.cursor + 1).min(self.play_order.len());
        self.play_order.insert(at, new_idx);
    }

    /// 导出可持久化的会话形状。
    pub fn to_session(&self, position_ms: u64, volume: u8, muted: bool, was_playing: bool) -> Session {
        Session {
            playlist_id: None,
            browse_playlist_id: None,
            queue: self.queue.clone(),
            cursor: self.cursor,
            play_order: self.play_order.clone(),
            position_ms,
            volume,
            muted,
            shuffle: self.shuffle,
            repeat: self.repeat,
            was_playing,
        }
    }
}
