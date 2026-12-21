use crate::model::Profile;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub fn default_path() -> PathBuf {
    let portable = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.join("display_profiles.json")));
    if let Some(p) = portable.filter(|p| p.exists()) {
        return p;
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
        .join("DisplayMaster")
        .join("display_profiles.json")
}
pub fn load(path: &Path) -> Result<Vec<Profile>, String> {
    match fs::read(path) {
        Ok(data) => serde_json::from_slice(&data)
            .map_err(|e| format!("{}: {e}. The file was preserved.", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}
pub fn save(path: &Path, profiles: &[Profile]) -> Result<(), String> {
    // Never overwrite an unreadable or malformed legacy profile store.
    load(path)?;
    for p in profiles {
        p.validate()?;
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    if path.exists() {
        let backup = path.with_extension("json.bak");
        if !backup.exists() {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&backup)
                .map_err(|e| e.to_string())?;
            file.write_all(&fs::read(path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
        }
    }
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    serde_json::to_writer_pretty(&mut file, profiles).map_err(|e| e.to_string())?;
    file.write_all(b"\n").map_err(|e| e.to_string())?;
    file.as_file().sync_all().map_err(|e| e.to_string())?;
    file.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Mode;
    #[test]
    fn malformed_store_is_not_replaced() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("profiles.json");
        fs::write(&p, "broken").unwrap();
        assert!(save(&p, &[]).is_err());
        assert_eq!(fs::read_to_string(p).unwrap(), "broken");
    }
    #[test]
    fn roundtrip_replace_backup_and_delete() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("nested/profiles.json");
        assert!(load(&p).unwrap().is_empty());
        assert!(!p.parent().unwrap().exists());
        let mut profile = Profile {
            id: "1".into(),
            name: "Desk".into(),
            monitor_device: "DISPLAY1".into(),
            mode: Mode::default(),
            ..Profile::default()
        };
        save(&p, &[profile.clone()]).unwrap();
        let first = fs::read(&p).unwrap();
        profile.name = "Gaming".into();
        save(&p, &[profile]).unwrap();
        assert_eq!(load(&p).unwrap()[0].name, "Gaming");
        assert_eq!(fs::read(p.with_extension("json.bak")).unwrap(), first);
        save(&p, &[]).unwrap();
        assert!(load(&p).unwrap().is_empty());
        assert_eq!(fs::read(p.with_extension("json.bak")).unwrap(), first);
    }
}
