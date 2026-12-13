//! Entrées stables des cas d'usage exposés aux différents adaptateurs.

mod academic;
mod audio;
mod digest;
mod maintenance;
mod questions;
mod quiz;
mod resources;
mod review;
mod topics;

pub use academic::*;
pub use audio::*;
pub use digest::*;
pub use maintenance::*;
pub use questions::*;
pub use quiz::*;
pub use resources::*;
pub use review::*;
pub use topics::*;

#[cfg(test)]
mod read_contract_tests;
#[cfg(test)]
mod tests;
