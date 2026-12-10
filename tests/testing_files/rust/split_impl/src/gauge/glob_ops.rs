use super::*;

impl Gauge {
    pub fn widest(&self) -> u32 {
        self.peak()
    }
}
