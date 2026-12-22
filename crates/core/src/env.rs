//! An AppImage points library and data variables into itself. Programs we start (ffmpeg,
//! LibreOffice, whatever opens a file) must not inherit that.

use std::process::Command;

/// The variables to change before starting a host program: `None` removes it.
pub fn host_env(appdir: Option<&str>, vars: impl Iterator<Item = (String, String)>) -> Vec<(String, Option<String>)> {
    let Some(appdir) = appdir.filter(|a| !a.is_empty()) else { return Vec::new() };
    let mut out = vec![("APPDIR".to_string(), None), ("APPIMAGE".into(), None), ("ARGV0".into(), None), ("OWD".into(), None)];
    let vars: Vec<(String, String)> = vars.collect();
    // The AppImage's GTK hook also forces a theme, which would override the user's own.
    let get = |name: &str| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v);
    if get("GTK_THEME").is_some() && get("GTK_THEME") == get("APPIMAGE_GTK_THEME") {
        out.extend([("GTK_THEME".into(), None), ("APPIMAGE_GTK_THEME".into(), None)]);
    }
    for (key, value) in vars {
        if !value.contains(appdir) || out.iter().any(|(k, _)| *k == key) {
            continue;
        }
        let kept: Vec<&str> = value.split(':').filter(|part| !part.is_empty() && !part.starts_with(appdir)).collect();
        out.push((key, (!kept.is_empty()).then(|| kept.join(":"))));
    }
    out
}

pub fn changes() -> Vec<(String, Option<String>)> {
    let vars = std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)));
    host_env(std::env::var("APPDIR").ok().as_deref(), vars)
}

pub fn clean(command: &mut Command) {
    for (key, value) in changes() {
        match value {
            Some(v) => command.env(key, v),
            None => command.env_remove(key),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_appimage_parts_are_removed() {
        let vars = [
            ("PATH", "/tmp/.m/usr/bin:/usr/bin"),
            ("GTK_PATH", "/tmp/.m/usr/lib/gtk"),
            ("HOME", "/home/x"),
            ("GTK_THEME", "Adwaita:light"),
            ("APPIMAGE_GTK_THEME", "Adwaita:light"),
        ];
        let got = host_env(Some("/tmp/.m"), vars.into_iter().map(|(a, b)| (a.into(), b.into())));
        assert!(got.contains(&("PATH".into(), Some("/usr/bin".into()))));
        assert!(got.contains(&("GTK_PATH".into(), None)));
        assert!(got.contains(&("GTK_THEME".into(), None)));
        assert!(!got.iter().any(|(k, _)| k == "HOME"));
        assert!(host_env(None, std::iter::empty()).is_empty());
    }
}
