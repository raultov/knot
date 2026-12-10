pub mod glob_ops;
pub mod ops;
pub mod path_ops;

pub struct Gauge;

impl Gauge {
    pub fn reading(&self) -> u32 {
        1
    }

    pub fn peak(&self) -> u32 {
        9
    }

    pub fn floor(&self) -> u32 {
        0
    }
}
