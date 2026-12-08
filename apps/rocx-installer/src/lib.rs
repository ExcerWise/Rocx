#![forbid(unsafe_code)]

//! Cross-platform `Rocx` installer library (`cli` and `gui` modules).

pub mod cli;
pub mod gui;

/// Runs the dual-mode installer CLI/GUI entrypoint for `identity`.
pub fn run_installer_main(identity: rocx_install::InstallIdentity) {
    let cmd = match cli::parse_installer_args(std::env::args()) {
        Ok(cmd) => cmd,
        Err(err) => {
            #[cfg(windows)]
            rocx_install::platform::windows::attach_parent_console_if_present();
            eprintln!("{}: {err}", identity.installer_binary_name);
            std::process::exit(2);
        }
    };

    if matches!(cmd, cli::InstallerCommand::Gui) {
        gui::run_installer_gui_with_identity(identity);
        return;
    }

    #[cfg(windows)]
    rocx_install::platform::windows::attach_parent_console_if_present();

    let bin_name = identity.installer_binary_name.clone();
    if let Err(err) = cli::execute_cli_command_with_identity(identity, cmd) {
        eprintln!("{bin_name}: {err}");
        std::process::exit(1);
    }
}
