use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coverage {
    pub min_sources: usize,
    pub max_sources: Option<usize>,
    pub min_pages: u32,
}

impl Default for Coverage {
    fn default() -> Self {
        Self {
            min_sources: 0,
            max_sources: None,
            min_pages: 1,
        }
    }
}

impl Coverage {
    pub fn survey() -> Self {
        Self {
            min_sources: 15,
            max_sources: None,
            min_pages: 2,
        }
    }
}
