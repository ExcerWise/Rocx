//! OS-specific installation and document-type registration backends.

pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod mock;
#[cfg(windows)]
pub mod windows;

#[cfg(target_os = "linux")]
pub type NativeBackend = linux::LinuxBackend;
#[cfg(target_os = "macos")]
pub type NativeBackend = macos::MacosBackend;
#[cfg(windows)]
pub type NativeBackend = windows::WindowsBackend;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub type NativeBackend = linux::LinuxBackend;
