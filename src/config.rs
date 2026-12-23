use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    pub animations: bool,
    pub shadow: bool,
    pub transparency: bool,
    pub equalizer: bool,
    pub album_art: bool,
    pub volume_popup: bool,
    pub expand_on_hover: bool,
    pub show_seconds: bool,
    pub agent_alerts: bool,
    pub clipboard: bool,
    /// listen for `wake_phrase` and open the voice panel (microphone stays open while idle)
    pub wake_word: bool,
    pub wake_phrase: String,
    pub fps: u32,
    pub theme: usize,
    pub offset_x: i32,
    pub offset_y: i32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            animations: true,
            shadow: true,
            transparency: true,
            equalizer: true,
            album_art: true,
            volume_popup: true,
            expand_on_hover: true,
            show_seconds: false,
            agent_alerts: true,
            clipboard: true,
            wake_word: false,
            wake_phrase: "hey island".into(),
            fps: 60,
            theme: 0,
            offset_x: 0,
            // just below the GNOME top bar, so its clock stays clickable
            offset_y: 36,
        }
    }
}

fn path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"));
    base.join("dynamic-island/config.toml")
}

impl Config {
    pub fn load() -> Self {
        let p = path();
        match fs::read_to_string(&p) {
            Ok(s) => Self::parse(&s).unwrap_or_else(|e| {
                eprintln!("invalid {}, using defaults: {e}", p.display());
                // keep the user's file: the next toggle would overwrite it
                let _ = fs::copy(&p, p.with_extension("toml.bak"));
                Self::default()
            }),
            Err(_) => {
                let c = Self::default();
                c.save();
                c
            }
        }
    }

    fn parse(s: &str) -> Result<Self, toml::de::Error> {
        let mut c: Self = toml::from_str(s)?;
        c.fps = c.fps.clamp(10, 144);
        c.theme %= crate::ui::THEMES.len();
        c.offset_x = c.offset_x.clamp(-10_000, 10_000);
        c.offset_y = c.offset_y.clamp(-10_000, 10_000);
        Ok(c)
    }

    pub fn save(&self) {
        let p = path();
        let tmp = p.with_extension("tmp");
        let res = fs::create_dir_all(p.parent().unwrap())
            .and_then(|_| fs::write(&tmp, toml::to_string(self).unwrap()))
            .and_then(|_| fs::rename(&tmp, &p));
        if let Err(e) = res {
            eprintln!("could not save {}: {e}", p.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_partial_and_out_of_range() {
        let d = Config::default();
        assert_eq!(Config::parse(&toml::to_string(&d).unwrap()).unwrap(), d);
        let c = Config::parse("shadow = false\nfps = 0\ntheme = 99").unwrap();
        assert!(!c.shadow && c.animations);
        assert_eq!(c.fps, 10);
        assert!(c.theme < crate::ui::THEMES.len());
        assert!(Config::parse("fps = \"abc\"").is_err());
    }
}
