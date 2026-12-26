use crate::serial::{Config, Port};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use tokio_serial::{DataBits, FlowControl, Parity, StopBits};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    Serial,
    Ble,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Csv,
    Xlsx,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Division {
    Minutes(u32),
    Mib(u32),
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Thresholds {
    on_mv: u32,
    off_mv: u32,
    stance_ms: u32,
    swing_ms: u32,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Experiment {
    transport: Transport,
    port: Option<Port>,
    serial: Config,
    auto_reconnect: bool,
    format: Format,
    seconds: u32,
    refresh_ms: u32,
    millivolts: bool,
    gait: Option<Thresholds>,
    pub division: Option<Division>,
}

impl Default for Experiment {
    fn default() -> Self {
        Self {
            transport: Transport::Serial,
            port: None,
            auto_reconnect: false,
            serial: Config {
                baud_rate: 512000,
                data_bits: DataBits::Eight,
                parity: Parity::None,
                stop_bits: StopBits::One,
                flow_control: FlowControl::None,
            },
            format: Format::Csv,
            seconds: 10,
            refresh_ms: 160,
            millivolts: false,
            gait: None,
            division: None,
        }
    }
}

impl Experiment {
    fn is_default(&self) -> bool {
        self == &Self::default()
    }
    fn valid(&self) -> bool {
        matches!(self.seconds, 5 | 10 | 30)
            && matches!(self.refresh_ms, 160 | 500)
            && self.serial.supported()
            && self.port.as_ref().is_none_or(|p| {
                p.name.strip_prefix("COM").is_some_and(|v| {
                    !v.starts_with('0')
                        && !v.is_empty()
                        && v.bytes().all(|b| b.is_ascii_digit())
                        && v.len() <= 10
                }) && p.description.len() <= 2048
            })
            && (!self.auto_reconnect || self.port.is_some() && self.transport == Transport::Serial)
            && self.gait.is_none_or(|g| {
                g.off_mv < g.on_mv
                    && g.on_mv <= 19800
                    && (1..=60000).contains(&g.stance_ms)
                    && (1..=60000).contains(&g.swing_ms)
            })
            && match self.division {
                None => true,
                Some(Division::Minutes(n)) => (1..=1440).contains(&n),
                Some(Division::Mib(n)) => (16..=16384).contains(&n),
            }
    }

    // Exclude the workstation's port description. The actual endpoint is
    // already pinned by the selected device in the trial snapshot.
    pub fn snapshot(&self) -> serde_json::Value {
        let mut v = serde_json::json!(self);
        v.as_object_mut().unwrap().remove("port");
        v
    }
}

#[derive(Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Preferences {
    appearance: Appearance,
    #[serde(default, skip_serializing_if = "Experiment::is_default")]
    pub experiment: Experiment,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<PathBuf>,
}

const FILE: &str = "preferences.json";

impl Preferences {
    pub fn read(root: &Path) -> io::Result<Self> {
        let path = root.join(FILE);
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Ok(meta) if !meta.is_file() || meta.len() > 65536 => {
                return Err(io::Error::from(io::ErrorKind::InvalidData));
            }
            Err(error) => return Err(error),
            Ok(_) => {}
        }
        let value: Self = serde_json::from_reader(fs::File::open(path)?)?;
        value.check()?;
        Ok(value)
    }

    fn check(&self) -> io::Result<()> {
        if !self.experiment.valid() || self.directory.as_ref().is_some_and(|p| !p.is_absolute()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(())
    }

    pub fn write(&self, root: &Path) -> io::Result<()> {
        self.check()?;
        let mut draft = tempfile::NamedTempFile::new_in(root)?;
        serde_json::to_writer(&mut draft, self)?;
        draft.as_file().sync_all()?;
        draft.persist(root.join(FILE))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_saves_write_and_replace_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        assert_eq!(Preferences::read(path).unwrap(), Preferences::default());
        assert!(!path.join(FILE).exists());
        for appearance in [Appearance::Light, Appearance::System, Appearance::Dark] {
            let settings = Preferences {
                appearance,
                ..Default::default()
            };
            settings.write(path).unwrap();
            assert_eq!(Preferences::read(path).unwrap(), settings);
        }
        assert_eq!(path.read_dir().unwrap().count(), 1);
    }

    #[test]
    fn old_appearance_and_new_experiment_options_round_trip_without_implicit_writes() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join(FILE);
        fs::write(&file, r#"{"appearance":"dark"}"#).unwrap();
        let mut prefs = Preferences::read(root.path()).unwrap();
        assert_eq!(prefs.experiment, Experiment::default());
        prefs.experiment.seconds = 30;
        prefs.experiment.refresh_ms = 500;
        prefs.experiment.millivolts = true;
        prefs.directory = Some(root.path().join("实验数据"));
        fs::create_dir(prefs.directory.as_ref().unwrap()).unwrap();
        prefs.write(root.path()).unwrap();
        assert_eq!(Preferences::read(root.path()).unwrap(), prefs);
        let saved = fs::read(&file).unwrap();
        prefs.experiment.seconds = 0;
        assert!(prefs.write(root.path()).is_err());
        prefs.experiment.seconds = 10;
        prefs.experiment.auto_reconnect = true;
        assert!(prefs.write(root.path()).is_err());
        prefs.experiment.auto_reconnect = false;
        prefs.experiment.gait = Some(Thresholds {
            on_mv: 10,
            off_mv: 12,
            stance_ms: 1,
            swing_ms: 1,
        });
        assert!(prefs.write(root.path()).is_err());
        assert_eq!(fs::read(&file).unwrap(), saved);
    }

    #[test]
    fn invalid_settings_are_not_silently_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        for bad in [
            r#"{"appearance":"invalid"}"#,
            r#"{"appearance":"dark","path":"x"}"#,
            "{",
        ] {
            fs::write(dir.path().join(FILE), bad).unwrap();
            assert!(Preferences::read(dir.path()).is_err());
            assert_eq!(fs::read_to_string(dir.path().join(FILE)).unwrap(), bad);
        }
    }

    #[test]
    fn failed_save_keeps_destination_and_removes_draft() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(FILE)).unwrap();
        assert!(Preferences::default().write(dir.path()).is_err());
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
        assert!(dir.path().join(FILE).is_dir());
    }
}
