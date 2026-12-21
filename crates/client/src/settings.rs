//! What the game remembers between runs: a small text file of
//! `key = value` lines in the user's config directory.

use std::path::PathBuf;

use hills_net::{DEFAULT_PORT, PlayerKey};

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

/// This installation's key, by which a server knows us again when we
/// rejoin a match. Made up at random the first time and kept in
/// `player_key.txt` beside the settings, so it is still ours after the
/// game is restarted. If the file can't be read or written, the key lasts
/// for this run only.
pub fn player_key() -> PlayerKey {
    let path = path().map(|p| p.with_file_name("player_key.txt"));
    let saved = path
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|text| parse_key(&text));
    if let Some(key) = saved {
        return key;
    }
    let key = random_key();
    if let Some(path) = path {
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, format!("{key:016x}\n")));
        if let Err(e) = written {
            log::warn!("couldn't save the player key to {}: {e}", path.display());
        }
    }
    key
}

fn parse_key(text: &str) -> Option<PlayerKey> {
    PlayerKey::new(u64::from_str_radix(text.trim(), 16).ok()?)
}

/// A key nobody else is likely to have. The standard library's hasher is
/// seeded from the system's randomness; the clock and process id are
/// mixed in for good measure.
pub fn random_key() -> PlayerKey {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    if let Ok(now) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        hasher.write_u128(now.as_nanos());
    }
    PlayerKey::new(hasher.finish()).unwrap_or(PlayerKey::MAX)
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
    fn player_keys_parse_and_differ() {
        let key = random_key();
        assert_eq!(parse_key(&format!("{key:016x}\n")), Some(key));
        assert_eq!(parse_key("0"), None);
        assert_eq!(parse_key("not a key"), None);
        assert_ne!(random_key(), random_key());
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
