#![forbid(unsafe_code)]

use std::mem::size_of;

use rocx_i18n::{Locale, TextDirection};

#[test]
#[cfg(target_pointer_width = "64")]
fn i18n_types_fit_budgets() {
    assert_eq!(size_of::<Locale>(), 1);
    assert_eq!(size_of::<TextDirection>(), 1);
}
