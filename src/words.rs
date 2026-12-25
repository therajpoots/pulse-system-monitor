//! Things that every system calls differently.

/// Where deleted files wait.
pub const BIN: &str = if cfg!(windows) { "Recycle Bin" } else { "Trash" };

/// Who may change everything.
pub const ADMIN: &str = if cfg!(windows) { "administrator" } else { "root" };
