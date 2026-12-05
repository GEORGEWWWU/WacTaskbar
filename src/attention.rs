use std::collections::HashMap;

#[derive(Default)]
pub struct Attention {
    windows: HashMap<usize, u32>,
    bright: bool,
}

impl Attention {
    pub fn request(&mut self, window: usize, flashes: u32) {
        self.windows.insert(window, flashes.clamp(1, 20) * 2);
        self.bright = true;
    }
    pub fn clear(&mut self, window: usize) -> bool {
        self.windows.remove(&window).is_some()
    }
    pub fn tick(&mut self) {
        self.bright = !self.bright;
        for remaining in self.windows.values_mut() {
            *remaining = remaining.saturating_sub(1);
        }
    }
    pub fn animating(&self) -> bool {
        self.windows.values().any(|remaining| *remaining > 0)
    }
    pub fn alpha(&self, windows: impl Iterator<Item = usize>) -> Option<u32> {
        let remaining = windows
            .filter_map(|window| self.windows.get(&window))
            .max()?;
        Some(if *remaining == 0 || self.bright {
            76
        } else {
            22
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flashes_then_holds_attention_until_acknowledged() {
        let mut state = Attention::default();
        state.request(10, 3);
        assert_eq!(state.alpha([10].into_iter()), Some(76));
        state.tick();
        assert_eq!(state.alpha([10].into_iter()), Some(22));
        for _ in 0..5 {
            state.tick();
        }
        assert!(!state.animating());
        assert_eq!(state.alpha([10].into_iter()), Some(76));
        assert!(state.clear(10));
        assert_eq!(state.alpha([10].into_iter()), None);
    }
}
