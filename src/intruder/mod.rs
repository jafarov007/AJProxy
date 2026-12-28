mod attack;
mod markers;

pub use attack::{Attack, AttackType, Outcome, Plan};
pub use markers::{add_marker, auto_mark, clear_markers, count_positions};
