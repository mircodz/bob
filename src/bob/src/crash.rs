//! Panics are written to `~/.bob/crashes` so the report survives the terminal
//! teardown, and the next start points at it.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const SEEN: &str = ".seen";

pub(crate) fn directory() -> Option<PathBuf> {
    std::env::home_dir().map(|home| home.join(".bob").join("crashes"))
}

/// Records every panic. Only a panic on the UI thread tears down the
/// terminal and prints; other threads' panics are caught by the kernel and
/// printing them would corrupt the screen.
pub(crate) fn install(directory: PathBuf) {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let ui_thread = std::thread::current().name() == Some("main");
        if ui_thread {
            let _ = bob_ui::terminal::restore_terminal();
        }
        let report = write(&directory, &describe(info));
        if ui_thread {
            default(info);
            if let Ok(path) = report {
                eprintln!("Crash report saved to {}", path.display());
            }
        }
    }));
}

fn describe(info: &std::panic::PanicHookInfo<'_>) -> String {
    let message = info
        .payload()
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-text panic payload".into());
    let location = info
        .location()
        .map_or_else(String::new, ToString::to_string);
    format!(
        "bob {}\nthread: {}\npanicked at {location}:\n{message}\n\n{}\n",
        env!("CARGO_PKG_VERSION"),
        std::thread::current().name().unwrap_or("unnamed"),
        std::backtrace::Backtrace::force_capture()
    )
}

fn write(directory: &Path, text: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(directory)?;
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis());
    let path = directory.join(format!("{millis}-{}.log", std::process::id()));
    std::fs::write(&path, text)?;
    Ok(path)
}

/// A notice for reports written since the previous call, newest named.
pub(crate) fn unseen_notice(directory: &Path) -> Option<String> {
    let seen = directory.join(SEEN);
    let since = std::fs::metadata(&seen)
        .and_then(|metadata| metadata.modified())
        .ok();
    let mut reports: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(directory)
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "log"))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .filter(|(modified, _)| since.is_none_or(|since| *modified > since))
        .collect();
    reports.sort();
    let (_, newest) = reports.last()?;
    let _ = std::fs::write(&seen, "");
    Some(if reports.len() == 1 {
        format!(
            "bob hit an internal error in an earlier run; the report is in {}.",
            newest.display()
        )
    } else {
        format!(
            "bob hit {} internal errors in earlier runs; the latest report is in {}.",
            reports.len(),
            newest.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_are_announced_once_and_newest_first() {
        let directory = std::env::temp_dir().join(format!("bob-crashes-{}", uuid::Uuid::new_v4()));
        assert!(unseen_notice(&directory).is_none());
        let first = write(&directory, "first").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let second = write(&directory, "second").unwrap();
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "second");
        let notice = unseen_notice(&directory).unwrap();
        assert!(notice.contains("2 internal errors"), "{notice}");
        assert!(notice.contains(&second.display().to_string()), "{notice}");
        assert!(!notice.contains(&first.display().to_string()), "{notice}");
        assert!(unseen_notice(&directory).is_none());
        std::thread::sleep(std::time::Duration::from_millis(20));
        let third = write(&directory, "third").unwrap();
        let notice = unseen_notice(&directory).unwrap();
        assert!(notice.contains("an internal error"), "{notice}");
        assert!(notice.contains(&third.display().to_string()), "{notice}");
        std::fs::remove_dir_all(directory).unwrap();
    }
}
