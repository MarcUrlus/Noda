//! Timestamped rotating project backups.
//!
//! `Project::save()` already keeps one sibling `.bak` recovery copy. This
//! module adds the user-configured history: a copy of the previous project
//! file is staged before the atomic replace and committed only after the save
//! succeeds, then the oldest `.nodabckp` files for the same project are pruned.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{Preferences, Project};

/// A staged copy of the previous project file. Dropping it without `commit()`
/// leaves no backup behind, so a failed save cannot claim one was made.
pub struct PendingBackup {
    final_path: PathBuf,
    temp_path: PathBuf,
}

/// Result of one save with rotating backups enabled or disabled. Backup and
/// prune problems are reported without turning a successful project save into
/// a failed one, matching the existing `.bak` recovery behaviour.
#[derive(Clone, Debug, Default)]
pub struct SaveOutcome {
    pub backup: Option<PathBuf>,
    pub pruned: usize,
    pub backup_error: Option<String>,
    pub prune_error: Option<String>,
}

/// Save a project and keep the configured rotating backup history.
///
/// The previous file is staged first, the project save remains atomic, and the
/// staged copy is committed only after the save succeeds. This is the shared
/// path used by the app and by the end-to-end regression test.
pub fn save_project(
    project: &Project,
    path: &Path,
    prefs: &Preferences,
    allow_backup: bool,
) -> Result<SaveOutcome, String> {
    let mut outcome = SaveOutcome::default();
    let pending = if allow_backup {
        match prepare(path, prefs) {
            Ok(pending) => pending,
            Err(e) => {
                outcome.backup_error = Some(e);
                None
            }
        }
    } else {
        None
    };

    if let Err(e) = project.save(path) {
        if let Some(pending) = pending {
            pending.cancel();
        }
        return Err(e);
    }

    if let Some(pending) = pending {
        match pending.commit() {
            Ok(dest) => outcome.backup = Some(dest),
            Err(e) => outcome.backup_error = Some(e),
        }
    }

    let dir = prefs.backup_dir_for(path);
    match prune(&dir, path, prefs.backup_count) {
        Ok(n) => outcome.pruned = n,
        Err(e) => outcome.prune_error = Some(e),
    }
    Ok(outcome)
}

impl PendingBackup {
    pub fn commit(self) -> Result<PathBuf, String> {
        fs::rename(&self.temp_path, &self.final_path).map_err(|e| {
            format!(
                "commit backup {}: {}",
                self.final_path.display(),
                e
            )
        })?;
        Ok(self.final_path)
    }

    pub fn cancel(self) {
        let _ = fs::remove_file(&self.temp_path);
    }
}

/// Stage a copy of `project` in the configured backup folder.
pub fn prepare(project: &Path, prefs: &Preferences) -> Result<Option<PendingBackup>, String> {
    if prefs.backup_count == 0 || !project.is_file() {
        return Ok(None);
    }
    let dir = prefs.backup_dir_for(project);
    fs::create_dir_all(&dir)
        .map_err(|e| format!("create backup folder {}: {}", dir.display(), e))?;
    let key = backup_key(project);
    let stamp = utc_stamp();
    let final_path = dir.join(format!("{}_{}.nodabckp", key, stamp));
    let temp_path = dir.join(format!(
        ".{}_{}.{}.tmp",
        key,
        stamp,
        std::process::id()
    ));
    fs::copy(project, &temp_path)
        .map_err(|e| format!("stage backup {}: {}", temp_path.display(), e))?;
    Ok(Some(PendingBackup {
        final_path,
        temp_path,
    }))
}

/// Remove all but the newest `keep` backups belonging to `project`.
///
/// `keep == 0` only disables new backups; it deliberately leaves existing
/// history untouched so changing the preference cannot delete files.
pub fn prune(dir: &Path, project: &Path, keep: u32) -> Result<usize, String> {
    if keep == 0 || !dir.exists() {
        return Ok(0);
    }
    let prefix = format!("{}_", backup_key(project));
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)
        .map_err(|e| format!("read backup folder {}: {}", dir.display(), e))?
    {
        let entry = entry.map_err(|e| format!("read backup entry: {}", e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_backup = name.starts_with(&prefix)
            && Path::new(&name)
                .extension()
                .and_then(|e| e.to_str())
                == Some("nodabckp");
        if is_backup {
            files.push(entry.path());
        }
    }
    files.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    let mut removed = 0;
    for path in files.into_iter().skip(keep as usize) {
        fs::remove_file(&path)
            .map_err(|e| format!("remove old backup {}: {}", path.display(), e))?;
        removed += 1;
    }
    Ok(removed)
}

/// Stable filename key for one project. The short path hash prevents two
/// projects with the same display name from pruning each other's backups when
/// a shared backup folder is configured.
pub fn backup_key(project: &Path) -> String {
    let stem: String = project
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let stem = if stem.is_empty() { "project" } else { &stem };
    let hash = fnv1a(project.to_string_lossy().as_bytes()) as u32;
    format!("{}_{:08x}", stem, hash)
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for &byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Sortable UTC stamp: `YYYYMMDD_HHMMSS_microseconds`.
fn utc_stamp() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = now.as_secs() as i64;
    let days = seconds.div_euclid(86_400);
    let second_of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{:04}{:02}{:02}_{:02}{:02}{:02}_{:06}",
        year,
        month,
        day,
        second_of_day / 3600,
        (second_of_day % 3600) / 60,
        second_of_day % 60,
        now.subsec_nanos() / 1000
    )
}

/// Howard Hinnant's civil-from-days conversion; epoch day 0 is 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("noda-backup-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn civil_dates_start_at_the_unix_epoch() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(1), (1970, 1, 2));
    }

    #[test]
    fn backup_keys_are_sanitised_stable_and_path_specific() {
        let a = backup_key(Path::new("C:/shots/Shot 01.noda"));
        let b = backup_key(Path::new("C:/shots/Shot 01.noda"));
        let c = backup_key(Path::new("D:/other/Shot 01.noda"));
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(a.starts_with("Shot_01_"));
    }

    #[test]
    fn prepare_creates_a_nodabckp_copy_only_when_enabled() {
        let dir = test_dir("prepare");
        let project = dir.join("Shot_01.noda");
        fs::write(&project, b"first version").unwrap();
        let backups = dir.join("backups");
        let prefs = Preferences {
            backup_dir: Some(backups.clone()),
            ..Preferences::default()
        };

        let saved = prepare(&project, &prefs).unwrap().unwrap().commit().unwrap();
        assert_eq!(saved.extension().and_then(|e| e.to_str()), Some("nodabckp"));
        assert_eq!(fs::read(&saved).unwrap(), b"first version");

        let disabled = Preferences {
            backup_count: 0,
            ..prefs
        };
        assert!(prepare(&project, &disabled).unwrap().is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prune_keeps_the_newest_backups_for_one_project() {
        let dir = test_dir("prune");
        let project = dir.join("Shot_01.noda");
        let backups = dir.join("backups");
        fs::create_dir_all(&backups).unwrap();
        let key = backup_key(&project);
        for i in 0..4 {
            fs::write(
                backups.join(format!("{}_{:04}.nodabckp", key, i)),
                format!("v{}", i),
            )
            .unwrap();
        }
        let other = backups.join(format!("{}_0004.nodabckp", backup_key(Path::new("other.noda"))));
        fs::write(&other, "other").unwrap();

        let removed = prune(&backups, &project, 2).unwrap();
        assert_eq!(removed, 2);
        assert!(backups.join(format!("{}_0003.nodabckp", key)).exists());
        assert!(backups.join(format!("{}_0002.nodabckp", key)).exists());
        assert!(!backups.join(format!("{}_0001.nodabckp", key)).exists());
        assert!(other.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn zero_keep_preserves_existing_backups() {
        let dir = test_dir("zero_keep");
        let project = dir.join("Shot_01.noda");
        let backups = dir.join("backups");
        fs::create_dir_all(&backups).unwrap();
        let existing = backups.join(format!("{}_old.nodabckp", backup_key(&project)));
        fs::write(&existing, "keep me").unwrap();
        assert_eq!(prune(&backups, &project, 0).unwrap(), 0);
        assert!(existing.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_project_creates_rotating_backups_without_disturbing_bak() {
        let dir = test_dir("save_project");
        let project_path = dir.join("Shot_01.noda");
        let backups = dir.join("history");
        let prefs = Preferences {
            backup_dir: Some(backups.clone()),
            backup_count: 2,
            ..Preferences::default()
        };
        let mut project = Project::default();

        project.name = "first".into();
        let first = save_project(&project, &project_path, &prefs, true).unwrap();
        assert!(first.backup.is_none());
        let first_bytes = fs::read(&project_path).unwrap();

        project.name = "second".into();
        let second = save_project(&project, &project_path, &prefs, true).unwrap();
        let first_backup = second.backup.expect("second save must back up first version");
        assert_eq!(fs::read(&first_backup).unwrap(), first_bytes);
        assert_eq!(second.pruned, 0);

        project.name = "third".into();
        let third = save_project(&project, &project_path, &prefs, true).unwrap();
        assert!(third.backup.is_some());
        assert_eq!(third.pruned, 0);

        project.name = "fourth".into();
        let fourth = save_project(&project, &project_path, &prefs, true).unwrap();
        assert!(fourth.backup.is_some());
        assert_eq!(fourth.pruned, 1);

        let mut names: Vec<String> = fs::read_dir(&backups)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("nodabckp"))
            .map(|path| Project::load(&path).unwrap().name)
            .collect();
        names.sort();
        assert_eq!(names, ["second", "third"]);
        assert!(
            !fs::read_dir(&dir)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .any(|path| path.extension().and_then(|e| e.to_str()) == Some("nodabckp")),
            "backups must honour the configured folder"
        );

        let recovery = dir.join("Shot_01.noda.bak");
        assert!(recovery.exists());
        assert_eq!(Project::load(&recovery).unwrap().name, "third");
        assert_eq!(Project::load(&project_path).unwrap().name, "fourth");
        let _ = fs::remove_dir_all(&dir);
    }
}
