//! Where a client's own files live, on every platform Vibex ships.
//!
//! The TUI reads three environment variables that name a home outright, and
//! falls back to the user's own home directory when none of them is set. That
//! fallback is the only part that is platform-specific: `HOME` is a POSIX
//! convention, and Windows sets `USERPROFILE` instead. Reading `HOME` alone
//! therefore leaves the client unable to resolve a home at all on a stock
//! Windows shell, where the desktop app — which resolves through the same
//! library this module uses — finds one without trouble.
//!
//! Every reader that needs "the user's home directory" goes through
//! [`user_home`], so the two clients agree about where that is.

use std::ffi::OsString;
use std::path::PathBuf;

/// The current user's home directory.
///
/// `dirs` resolves the platform's own answer — `HOME` on Unix, the known
/// folder API (backed by `USERPROFILE`) on Windows — instead of assuming a
/// POSIX variable is exported. It is already in the workspace graph through
/// the database crate, so this adds no package.
pub fn user_home() -> Option<PathBuf> {
    dirs::home_dir().filter(|path| !path.as_os_str().is_empty())
}

/// The `.vibex` directory under the user's home, which every client treats as
/// the default place its own files live.
pub fn default_vibex_home() -> Option<PathBuf> {
    user_home().map(|home| home.join(".vibex"))
}

pub(crate) fn non_empty_env_path(value: OsString) -> Option<PathBuf> {
    if value.is_empty() {
        return None;
    }
    if let Some(text) = value.to_str()
        && text.trim().is_empty()
    {
        return None;
    }
    Some(PathBuf::from(value))
}

/// Resolves `<vibex_home>/tmp` from an optional `VIBEX_HOME` value and the
/// default `~/.vibex` location.
pub(crate) fn vibex_tmp_dir_from(
    env_vibex_home: Option<OsString>,
    default_home: Option<PathBuf>,
) -> Option<PathBuf> {
    env_vibex_home
        .and_then(non_empty_env_path)
        .or(default_home)
        .map(|home| home.join("tmp"))
}

pub(crate) fn vibex_home_env_value() -> Option<OsString> {
    #[cfg(test)]
    if let Some(overridden) = TEST_VIBEX_HOME.with(|cell| cell.borrow().clone()) {
        return overridden.map(PathBuf::into_os_string);
    }
    std::env::var_os("VIBEX_HOME")
}

/// The user-private temporary directory (`$VIBEX_HOME/tmp` or `~/.vibex/tmp`).
pub(crate) fn vibex_tmp_dir() -> Option<PathBuf> {
    vibex_tmp_dir_from(vibex_home_env_value(), default_vibex_home())
}

#[cfg(test)]
thread_local! {
    static TEST_VIBEX_HOME: std::cell::RefCell<Option<Option<PathBuf>>> =
        const { std::cell::RefCell::new(None) };
}

/// Safe, thread-local `VIBEX_HOME` override for unit tests so parallel tests
/// never mutate process-wide environment variables or pollute `~/.vibex`.
#[cfg(test)]
pub(crate) struct ScopedTestVibexHome {
    previous: Option<Option<PathBuf>>,
}

#[cfg(test)]
impl ScopedTestVibexHome {
    pub(crate) fn set(path: impl Into<PathBuf>) -> Self {
        let previous = TEST_VIBEX_HOME.with(|cell| cell.replace(Some(Some(path.into()))));
        Self { previous }
    }
}

#[cfg(test)]
impl Drop for ScopedTestVibexHome {
    fn drop(&mut self) {
        let previous = self.previous.take();
        TEST_VIBEX_HOME.with(|cell| {
            *cell.borrow_mut() = previous;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_home_is_absolute_and_not_empty() {
        let Some(home) = user_home() else {
            // A container can run with no home at all; the resolver reports
            // `None` there rather than inventing a directory.
            return;
        };
        assert!(home.is_absolute(), "user home must be absolute: {home:?}");
        assert!(!home.as_os_str().is_empty());
    }

    #[test]
    fn the_default_vibex_home_sits_under_the_user_home() {
        let Some(home) = user_home() else {
            return;
        };
        let Some(vibex) = default_vibex_home() else {
            panic!("a resolved user home must yield a vibex home");
        };
        assert_eq!(vibex, home.join(".vibex"));
    }
}
