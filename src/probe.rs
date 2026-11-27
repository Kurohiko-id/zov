//! Status penerima yang dibaca dari luar (OBS, Wave Link).
//!

use crate::policy::{Output, Status};
use std::sync::{Arc, Mutex, PoisonError};

pub mod obs;
pub mod wavelink;

/// Status bersama antara probe dan `net::serve`. Kunci hanya dipegang untuk salin/tulis satu nilai.
pub type Shared = Arc<Mutex<Status>>;

pub fn read(s: &Shared) -> Status {
    *s.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Probe Wave Link hanya mengisi `output`; `streaming` dibiarkan.
pub fn set_output(s: &Shared, output: Output) {
    s.lock().unwrap_or_else(PoisonError::into_inner).output = output;
}
