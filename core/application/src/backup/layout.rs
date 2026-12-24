//! Names of folders and files, and reading a manifest.

use std::time::{SystemTime, UNIX_EPOCH};

use domain::Manifest;
use domain::backup::{MANIFEST_FILE, MANIFEST_FORMAT};

/// The longest folder name made from a connection or database name, in bytes.
const MAX_SEGMENT: usize = 80;

/// A connection or database name as one folder name. Anything that a file system or a storage
/// service could read differently is replaced; the manifest keeps the real database name.
pub fn safe_segment(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        let c = if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.') {
            c
        } else {
            '_'
        };
        if out.len() + c.len_utf8() > MAX_SEGMENT {
            break;
        }
        out.push(c);
    }
    // No hidden folders, `.` or `..`, and no trailing dot or space (Windows drops them).
    let out = out.trim_matches([' ', '.']);
    if out.is_empty() {
        "_".to_owned()
    } else {
        out.to_owned()
    }
}

/// Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// The UTC time as RFC 3339 for the manifest, and as a folder name (no colons).
pub fn timestamp(at: SystemTime) -> (String, String) {
    let secs = at
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
    let (year, month, day) = civil(secs.div_euclid(86_400));
    let rest = secs.rem_euclid(86_400);
    let (h, m, s) = (rest / 3600, rest / 60 % 60, rest % 60);
    (
        format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}Z"),
        format!("{year:04}-{month:02}-{day:02}T{h:02}-{m:02}-{s:02}Z"),
    )
}

fn join(dir: &str, file: &str) -> String {
    let dir = dir.trim_end_matches('/');
    if dir.is_empty() {
        file.to_owned()
    } else {
        format!("{dir}/{file}")
    }
}

pub fn manifest_path(dir: &str) -> String {
    join(dir, MANIFEST_FILE)
}

/// Where the data of a backup is. The name comes from the manifest, which anyone may have
/// written, so it must be a plain file name in the same folder.
pub fn data_path(dir: &str, manifest: &Manifest) -> Result<String, String> {
    let name = manifest.data_file.as_str();
    if name.is_empty()
        || name == "."
        || name == ".."
        || name == MANIFEST_FILE
        || name.contains(['/', '\\', '\0'])
    {
        return Err("The manifest names a data file that is not beside it.".into());
    }
    Ok(join(dir, name))
}

/// Reads a manifest, refusing a format from a newer Fathom before anything else is looked at.
pub fn parse_manifest(bytes: &[u8]) -> Result<Manifest, String> {
    #[derive(serde::Deserialize)]
    struct Version {
        format_version: u32,
    }
    let damaged = |e: serde_json::Error| format!("The manifest cannot be read: {e}");
    let version: Version = serde_json::from_slice(bytes).map_err(damaged)?;
    if version.format_version > MANIFEST_FORMAT {
        return Err(format!(
            "This backup has manifest format {}, made by a newer Fathom than this one (which \
             reads up to {MANIFEST_FORMAT}). Update Fathom to use it.",
            version.format_version
        ));
    }
    serde_json::from_slice(bytes).map_err(damaged)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn names_become_single_harmless_folder_names() {
        for (name, folder) in [
            ("shop", "shop"),
            ("a b\"c", "a b_c"),
            ("--foo", "--foo"),
            ("../../etc", "_.._etc"),
            ("..", "_"),
            (".hidden.", "hidden"),
            ("a/b\\c\0d", "a_b_c_d"),
            ("données ü", "données ü"),
            ("", "_"),
        ] {
            assert_eq!(safe_segment(name), folder, "{name:?}");
        }
        assert!(safe_segment(&"é".repeat(200)).len() <= MAX_SEGMENT);
    }

    #[test]
    fn times_are_utc_and_safe_in_file_names() {
        let at = |secs| timestamp(UNIX_EPOCH + Duration::from_secs(secs));
        assert_eq!(at(0).0, "1970-01-01T00:00:00Z");
        assert_eq!(at(951_782_399).0, "2000-02-28T23:59:59Z");
        assert_eq!(at(951_782_400).0, "2000-02-29T00:00:00Z");
        assert_eq!(at(1_800_000_000).0, "2027-01-15T08:00:00Z");
        assert_eq!(at(1_800_000_000).1, "2027-01-15T08-00-00Z");
    }

    fn manifest() -> Manifest {
        Manifest {
            format_version: MANIFEST_FORMAT,
            engine: "postgres".into(),
            server_version: "18".into(),
            tool_version: None,
            fathom_version: "0".into(),
            database: "d".into(),
            content: Default::default(),
            tables: Vec::new(),
            created_at: "2027-01-15T08:00:00Z".into(),
            dump_format: "custom".into(),
            data_file: "dump.pgdump".into(),
            size: 1,
            sha256: "00".into(),
            properties: Default::default(),
            warnings: Vec::new(),
        }
    }

    #[test]
    fn a_newer_format_is_refused_even_if_it_looks_nothing_like_this_one() {
        let err = parse_manifest(br#"{"format_version": 2, "brand_new": []}"#).unwrap_err();
        assert!(err.contains("newer Fathom"), "{err}");
        assert!(parse_manifest(b"not json").is_err());
        let bytes = serde_json::to_vec(&manifest()).unwrap();
        assert_eq!(parse_manifest(&bytes), Ok(manifest()));
    }

    #[test]
    fn a_data_file_outside_the_backup_folder_is_refused() {
        assert_eq!(data_path("a/b", &manifest()), Ok("a/b/dump.pgdump".into()));
        for bad in ["", "..", "../x", "/etc/passwd", "a\\b", "manifest.json"] {
            let m = Manifest {
                data_file: bad.into(),
                ..manifest()
            };
            assert!(data_path("a/b", &m).is_err(), "{bad:?}");
        }
    }
}
