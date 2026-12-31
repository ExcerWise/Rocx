use rocx_commands::{EditorSession, SessionConfig};
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_i18n::{Locale, catalog};
use rocx_paint_ir::{DisplayCommand, PageDisplayList, Rgba8, kurbo};

use crate::profile::ProfilePathsDesktopExt as _;
use crate::state::ActiveDialog;

use super::{
    DialogHost, confirm_dialog_commands, dialog_title_for_kind, fmt_key, format_num_trim,
    parse_bounded_f64, print_dialog,
};

mod dialog_command_batch;
mod dialog_f1_help;
mod dialog_titles_validation;
#[cfg(not(target_os = "macos"))]
pub(in crate::ui) mod headless;
mod input_button_heights;
mod minimal_document_smoke;
