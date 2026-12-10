impl super::Gauge {
    pub fn lowest(&self) -> u32 {
        self.floor()
    }
}
