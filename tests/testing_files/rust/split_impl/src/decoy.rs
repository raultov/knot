pub struct Gauge;

impl Gauge {
    pub fn reading(&self) -> u32 {
        42
    }

    pub fn peak(&self) -> u32 {
        99
    }

    pub fn floor(&self) -> u32 {
        40
    }
}
