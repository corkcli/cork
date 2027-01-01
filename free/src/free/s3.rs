//! The free version has no object storage; the cloud's lives in Cork's private
//! repo. These are its free answers, under the same names, so the engine
//! builds and runs on one machine without it.

/// A bucket there never is: nothing can make one.
pub enum Bucket {}

impl Bucket {
    /// The bucket the environment names: never one, here.
    pub fn from_env() -> Option<Bucket> {
        None
    }
}
