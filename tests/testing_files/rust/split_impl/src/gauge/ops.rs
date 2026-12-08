use super::Gauge;

impl Gauge {
    pub fn sample_twice(&self) -> u32 {
        self.reading() + self.reading()
    }
}
