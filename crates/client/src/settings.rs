//! What the game remembers between runs: a small text file of
//! `key = value` lines in the user's config directory.

use std::path::PathBuf;

use hills_net::DEFAULT_PORT;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The last address joined.
    pub join_addr: String,
    /// The last port hosted on.
    pub host_port: String,
    /// Sound volume, 0 (off) to 1.
    pub volume: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            join_addr: "127.0.0.1".into(),
            host_port: DEFAULT_PORT.to_string(),
            volume: 0.6,
        }
    }
}

impl Settings {
    /// Reads settings text. Unknown keys and lines that don't parse are
    /// skipped, so an old or hand-edited file never stops the game.
    pub fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            match key.trim() {
                "join_addr" => settings.join_addr = value.to_string(),
                "host_port" => settings.host_port = value.to_string(),
                "volume" => {
                    if let Ok(v) = value.parse::<f32>()
                        && v.is_finite()
                    {
                        settings.volume = v.clamp(0.0, 1.0);
                    }
                }
                _ => {}
            }
        }
        settings
    }

    pub fn to_text(&self) -> String {
        format!(
            "join_addr = {}\nhost_port = {}\nvolume = {:.2}\n",
            self.join_addr.trim(),
            self.host_port.trim(),
            self.volume
        )
    }

    /// The saved settings, or the defaults if there are none.
    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    /// Saves them. Failing to is not worth interrupting the player for.
    pub fn save(&self) {
        let Some(path) = path() else { return };
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, self.to_text()));
        if let Err(e) = written {
            log::warn!("couldn't save settings to {}: {e}", path.display());
        }
    }
}

/// `$XDG_CONFIG_HOME/hills/settings.txt`, `~/.config/hills/settings.txt`,
/// or on Windows `%APPDATA%\hills\settings.txt`.
fn path() -> Option<PathBuf> {
    let dir = |var: &str| {
        std::env::var_os(var)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = dir("XDG_CONFIG_HOME")
        .or_else(|| dir("APPDATA"))
        .or_else(|| Some(dir("HOME")?.join(".config")))?;
    Some(base.join("hills").join("settings.txt"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_round_trip() {
        let settings = Settings {
            join_addr: "192.168.1.20:5000".into(),
            host_port: "5000".into(),
            volume: 0.25,
        };
        assert_eq!(Settings::parse(&settings.to_text()), settings);
    }

    #[test]
    fn odd_files_fall_back_to_defaults() {
        let defaults = Settings::default();
        assert_eq!(Settings::parse(""), defaults);
        assert_eq!(
            Settings::parse("nonsense\nvolume = loud\ncolor = 3\njoin_addr =\n"),
            defaults
        );
        // Out of range is pulled in.
        assert_eq!(Settings::parse("volume = 3").volume, 1.0);
        assert_eq!(Settings::parse("volume = -1").volume, 0.0);
        let partial = Settings::parse("  host_port=1234  \n");
        assert_eq!(partial.host_port, "1234");
        assert_eq!(partial.join_addr, defaults.join_addr);
    }
}
