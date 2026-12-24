//! Server-side persistence: presets (`<presets_dir>/<name>.json`) and
//! `labels.json`. Both live in git-ignored, runtime data directories.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

use crate::state::{Labels, MotuState, Preset, PRESET_SCHEMA_VERSION};

/// Preset names: 1–64 chars of `[A-Za-z0-9 _.-]`, not starting with `.`
/// (no path separators → no traversal outside `presets_dir`).
pub fn validate_name(name: &str) -> Result<()> {
    let ok_len = (1..=64).contains(&name.chars().count());
    let ok_chars = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.'));
    if !ok_len || !ok_chars || name.starts_with('.') || name.trim() != name {
        bail!("invalid preset name {name:?} (1-64 chars: letters, digits, space, _ - .)");
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct PresetStore {
    dir: PathBuf,
}

impl PresetStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn path(&self, name: &str) -> Result<PathBuf> {
        validate_name(name)?;
        Ok(self.dir.join(format!("{name}.json")))
    }

    pub async fn load(&self, name: &str) -> Result<Preset> {
        let path = self.path(name)?;
        let text = tokio::fs::read_to_string(&path)
            .await
            .with_context(|| format!("cannot read preset {}", path.display()))?;
        parse_preset(name, &text).with_context(|| format!("invalid preset {}", path.display()))
    }

    pub async fn save(&self, name: &str, state: &MotuState) -> Result<Preset> {
        let path = self.path(name)?;
        let preset = Preset {
            schema_version: PRESET_SCHEMA_VERSION,
            name: name.to_owned(),
            state: state.clone(),
        };
        tokio::fs::create_dir_all(&self.dir)
            .await
            .with_context(|| format!("cannot create {}", self.dir.display()))?;
        write_atomic(&path, &serde_json::to_vec_pretty(&preset)?).await?;
        Ok(preset)
    }

    /// Sorted preset names; a missing directory is an empty list.
    pub async fn list(&self) -> Result<Vec<String>> {
        let mut names = Vec::new();
        let mut dir = match tokio::fs::read_dir(&self.dir).await {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(names),
            Err(e) => return Err(e).with_context(|| format!("cannot list {}", self.dir.display())),
        };
        while let Some(entry) = dir.next_entry().await? {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "json") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    if validate_name(stem).is_ok() {
                        names.push(stem.to_owned());
                    }
                }
            }
        }
        names.sort();
        Ok(names)
    }

    /// Removes `<name>.json`. A missing preset is an error (nothing was deleted).
    pub async fn delete(&self, name: &str) -> Result<()> {
        let path = self.path(name)?;
        tokio::fs::remove_file(&path)
            .await
            .with_context(|| format!("cannot delete preset {name:?}"))
    }

    /// Renames a preset: written under the new name (its `name` field too), then the old file
    /// is removed. Refused when the new name is taken, so nothing is ever overwritten.
    pub async fn rename(&self, from: &str, to: &str) -> Result<Preset> {
        let target = self.path(to)?;
        if from == to {
            bail!("the new name is the same as the old one");
        }
        if tokio::fs::try_exists(&target).await.unwrap_or(false) {
            bail!("a preset named {to:?} already exists");
        }
        let mut preset = self.load(from).await?;
        preset.name = to.to_owned();
        write_atomic(&target, &serde_json::to_vec_pretty(&preset)?).await?;
        self.delete(from).await?;
        Ok(preset)
    }

    /// The hidden file with the presets the Simple view leaves out. Its name starts with a
    /// `.`, which no preset name may, so it never shows up in [`Self::list`].
    fn hidden_path(&self) -> PathBuf {
        self.dir.join(SIMPLE_HIDDEN_FILE)
    }

    /// Presets not shown in the Simple view (sorted, unique). A missing file is an empty list;
    /// invalid names in it are dropped.
    pub async fn load_hidden(&self) -> Result<Vec<String>> {
        let text = match tokio::fs::read_to_string(self.hidden_path()).await {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e).context("cannot read the Simple view preset list"),
        };
        let file: HiddenFile =
            serde_json::from_str(&text).context("invalid Simple view preset list")?;
        let mut names: Vec<String> = file
            .hidden_in_simple
            .into_iter()
            .filter(|n| validate_name(n).is_ok())
            .collect();
        names.sort();
        names.dedup();
        Ok(names)
    }

    pub async fn save_hidden(&self, names: &[String]) -> Result<()> {
        tokio::fs::create_dir_all(&self.dir)
            .await
            .with_context(|| format!("cannot create {}", self.dir.display()))?;
        let file = HiddenFile {
            hidden_in_simple: names.to_vec(),
        };
        write_atomic(&self.hidden_path(), &serde_json::to_vec_pretty(&file)?).await
    }
}

/// `<presets_dir>/.simple-view.json`: presets the Simple view does not list.
pub const SIMPLE_HIDDEN_FILE: &str = ".simple-view.json";

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct HiddenFile {
    hidden_in_simple: Vec<String>,
}

/// Parse a preset file (D15).
///
/// - Older files (lower or missing `schema_version`) load: missing fields take
///   their defaults, unknown fields are ignored, the result is upgraded to the
///   current version in memory (and on disk at the next save).
/// - Files written by a *newer* cuemix-web are refused with a clear message
///   (e.g. after a rollback) instead of being silently misread.
pub fn parse_preset(name: &str, text: &str) -> Result<Preset> {
    let mut raw: serde_json::Value = serde_json::from_str(text)?;
    // Missing = written before versioning (v0, same layout as v1).
    let version = raw
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    if version > u64::from(PRESET_SCHEMA_VERSION) {
        bail!(
            "preset {name:?} uses format v{version} but this cuemix-web reads up to v{PRESET_SCHEMA_VERSION}; \
             update cuemix-web (cuemix-update) to load it"
        );
    }
    let old_dsp = version < 2;
    if old_dsp {
        drop_v1_dsp(&mut raw);
    }
    let mut preset: Preset = serde_json::from_value(raw)?;
    if old_dsp {
        // Defaults shaped for the preset's own topology.
        preset.state.reset_dsp();
    }
    Ok(Preset {
        schema_version: PRESET_SCHEMA_VERSION,
        name: name.to_owned(),
        ..preset
    })
}

/// v1 → v2: the per-mixer-input DSP (`channels`) and the old reverb block
/// (with its separate sends) do not match the hardware and cannot be mapped
/// onto it, so they are dropped. Mixes, preamps, trims, control room,
/// routing and clock keep their v1 layout.
fn drop_v1_dsp(raw: &mut serde_json::Value) {
    if let Some(state) = raw
        .get_mut("state")
        .and_then(serde_json::Value::as_object_mut)
    {
        state.remove("channels");
        state.remove("reverb");
    }
}

/// Load `labels.json`; missing file = no labels.
pub async fn load_labels(path: &Path) -> Result<Labels> {
    let mut labels: Labels = read_json(path).await?.unwrap_or_default();
    // The file is not more trusted than a client: an entry that would be refused
    // when sent (control or bidi characters, a colour that is not #RRGGBB, which the
    // UI puts in a style attribute) is dropped instead of being shown.
    labels.channels.retain(|_, l| l.validate().is_ok());
    Ok(labels)
}

pub async fn save_labels(path: &Path, labels: &Labels) -> Result<()> {
    write_json(path, labels, false).await
}

/// Read a JSON data file; `None` when it does not exist.
pub(crate) async fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match tokio::fs::read_to_string(path).await {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .with_context(|| format!("invalid {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

/// Pretty-printed JSON, written atomically after creating the parent directory; `private`
/// files (a secret inside) are created `0600` on Unix (owner only), never readable by others,
/// not even for a moment.
pub(crate) async fn write_json<T: serde::Serialize>(
    path: &Path,
    value: &T,
    private: bool,
) -> Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    write_atomic_mode(path, &serde_json::to_vec_pretty(value)?, private).await
}

/// Write to `<path>.tmp` then rename, so a crash never leaves a half file.
pub(crate) async fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomic_mode(path, bytes, false).await
}

async fn write_atomic_mode(path: &Path, bytes: &[u8], private: bool) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    // A name of its own per call: two writers of the same file never share a temporary one.
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let written = async {
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        if private {
            options.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = private;
        let mut file = options
            .open(&tmp)
            .await
            .with_context(|| format!("cannot create {}", tmp.display()))?;
        file.write_all(bytes)
            .await
            .with_context(|| format!("cannot write {}", tmp.display()))?;
        // Data on disk before the rename, so power loss never leaves a torn file.
        file.sync_all()
            .await
            .with_context(|| format!("cannot sync {}", tmp.display()))?;
        drop(file);
        tokio::fs::rename(&tmp, path)
            .await
            .with_context(|| format!("cannot replace {}", path.display()))
    }
    .await;
    if written.is_err() {
        // Never leave the temporary file behind.
        let _ = tokio::fs::remove_file(&tmp).await;
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{ChannelLabel, Param};
    use crate::test_tmp::test_dir;

    #[tokio::test]
    async fn delete_rename_and_the_simple_view_list() {
        let dir = test_dir("test", "manage");
        let store = PresetStore::new(&*dir);
        let st = MotuState::new(crate::state::Topology::default());
        store.save("Evening", &st).await.unwrap();
        store.save("Live", &st).await.unwrap();
        // Rename: new file, new inner name, old one gone; never over an existing preset.
        let p = store.rename("Evening", "Night").await.unwrap();
        assert_eq!(p.name, "Night");
        assert_eq!(store.load("Night").await.unwrap().name, "Night");
        assert_eq!(store.list().await.unwrap(), vec!["Live", "Night"]);
        assert!(store.rename("Night", "Live").await.is_err());
        assert!(store.rename("Night", "../x").await.is_err());
        assert!(store.rename("Gone", "Other").await.is_err());
        // Delete.
        store.delete("Live").await.unwrap();
        assert!(store.delete("Live").await.is_err());
        assert_eq!(store.list().await.unwrap(), vec!["Night"]);
        // The Simple view list lives in a dot file that is never listed as a preset.
        assert!(store.load_hidden().await.unwrap().is_empty());
        store
            .save_hidden(&["Night".into(), "../bad".into()])
            .await
            .unwrap();
        assert_eq!(store.load_hidden().await.unwrap(), vec!["Night"]);
        assert_eq!(store.list().await.unwrap(), vec!["Night"]);
        let _ = tokio::fs::remove_dir_all(dir).await;
    }

    #[test]
    fn names() {
        for ok in ["default", "Live Set 2", "a.b_c-d"] {
            assert!(validate_name(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "../etc",
            "a/b",
            "a\\b",
            ".hidden",
            " pad",
            "x".repeat(65).as_str(),
            "é",
        ] {
            assert!(validate_name(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn save_load_list() {
        let dir = test_dir("test", "presets");
        let store = PresetStore::new(&*dir);
        assert_eq!(store.list().await.ok(), Some(vec![]));
        let mut state = MotuState::default();
        let _ = state.apply(&Param::Dim { on: true });
        assert!(store.save("b", &state).await.is_ok());
        assert!(store.save("a", &MotuState::default()).await.is_ok());
        assert_eq!(store.list().await.ok(), Some(vec!["a".into(), "b".into()]));
        let loaded = store.load("b").await.ok();
        assert_eq!(loaded.map(|p| p.state), Some(state));
        assert!(store.load("missing").await.is_err());
        assert!(store.load("../x").await.is_err());
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[tokio::test]
    async fn a_failed_write_leaves_no_temporary_file() {
        let dir = test_dir("test", "atomic");
        // The target is a directory: the final rename fails.
        let target = dir.join("busy");
        tokio::fs::create_dir_all(&target).await.unwrap();
        assert!(write_atomic(&target, b"{}").await.is_err());
        let mut rd = tokio::fs::read_dir(&dir).await.unwrap();
        let mut names = Vec::new();
        while let Some(e) = rd.next_entry().await.unwrap() {
            names.push(e.file_name().to_string_lossy().into_owned());
        }
        assert_eq!(names, vec!["busy".to_owned()], "{names:?}");
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[tokio::test]
    async fn labels_round_trip() {
        let dir = test_dir("test", "labels");
        let path = dir.join("labels.json");
        assert_eq!(load_labels(&path).await.ok(), Some(Labels::default()));
        let mut labels = Labels::default();
        labels.channels.insert(
            3,
            ChannelLabel {
                name: "Kick".into(),
                color: Some("#EF4444".into()),
            },
        );
        assert!(save_labels(&path, &labels).await.is_ok());
        assert_eq!(load_labels(&path).await.ok(), Some(labels));
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
}

#[cfg(test)]
mod compat_tests {
    use super::*;
    use crate::state::{Param, Reverb, Topology};
    use crate::test_tmp::test_dir;

    /// Frozen v1 preset (written by cuemix-web 0.3). Never edit it: it guards
    /// that later versions keep reading presets saved then.
    const V1_FIXTURE: &str = include_str!("../tests/fixtures/preset-v1.json");
    /// Frozen v2 preset (hardware-shaped DSP). Never edit it either.
    const V2_FIXTURE: &str = include_str!("../tests/fixtures/preset-v2.json");

    #[test]
    fn frozen_v1_fixture_still_loads() {
        let p = parse_preset("Live set", V1_FIXTURE);
        assert!(p.is_ok(), "{p:?}");
        let p = p.unwrap_or_else(|_| unreachable!());
        assert_eq!(p.schema_version, PRESET_SCHEMA_VERSION);
        assert_eq!(p.state.topology, Topology::ULTRALITE_MK5);
        assert!(p.state.control_room.mono);
        assert_eq!(p.state.main.db, -8.0);
        assert_eq!(p.state.mixes[0].channels[0].gain, 0.5, "mixes migrate");
        assert!(p.state.clone().normalized().is_ok());
    }

    #[test]
    fn v1_dsp_and_reverb_are_replaced_by_hardware_defaults() {
        // The v1 fixture has a non-default EQ band (ch 1, band 2) and the old
        // reverb block with 32 sends: neither survives the migration.
        let p = parse_preset("Live set", V1_FIXTURE).unwrap_or_else(|e| panic!("{e}"));
        let fresh = MotuState::new(p.state.topology);
        assert_eq!(p.state.input_eq, fresh.input_eq);
        assert_eq!(p.state.compressors, fresh.compressors);
        assert_eq!(p.state.gates, fresh.gates);
        assert_eq!(p.state.output_eq, fresh.output_eq);
        assert_eq!(p.state.reverb, fresh.reverb);
        assert_eq!(p.state.clock, fresh.clock, "v1 clock has the v2 layout");

        // Same for an old file whose reverb fields overlap the new names.
        let text = r#"{"schema_version":1,"name":"r","state":{
            "reverb":{"enabled":true,"predelay_ms":7.0,"sends":[1.0]},
            "control_room":{"talkback":true}}}"#;
        let p = parse_preset("r", text).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(p.state.reverb, Reverb::default());
        assert!(p.state.control_room.talkback);
        assert!(p.state.normalized().is_ok());
    }

    #[test]
    fn a_v1_reverb_that_no_longer_parses_is_dropped() {
        let text = r#"{"schema_version":1,"name":"r","state":{
            "reverb":{"preset":"hall","decay":"long"},
            "control_room":{"mono":true}}}"#;
        let p = parse_preset("r", text).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(p.state.reverb, Reverb::default());
        assert!(p.state.control_room.mono);
    }

    #[test]
    fn v1_migration_follows_the_preset_topology() {
        let text = r#"{"schema_version":1,"name":"t","state":{
            "topology":{"mixes":1,"mixer_inputs":2,"preamps":4,"mic_inputs":1,
                        "routing_inputs":1,"routing_outputs":1},
            "mixes":[{"name":"A","channels":[{},{}]}],
            "preamps":[{},{},{},{}],
            "routing":{"matrix":[[false]]}}}"#;
        let p = parse_preset("t", text).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(p.state.input_eq.len(), 4);
        assert_eq!(p.state.compressors.len(), 4);
        assert_eq!(p.state.gates.len(), 1);
        assert!(p.state.normalized().is_ok());
    }

    #[test]
    fn frozen_v2_fixture_loads_unchanged() {
        let p = parse_preset("Live set", V2_FIXTURE).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(p.state.input_eq[1][2].gain_db, 4.0);
        assert_eq!(p.state.compressors[0].makeup, 2.0);
        assert!(!p.state.gates[1].bypass);
        assert_eq!(p.state.reverb.decay, 40.0);
        assert!(p.state.normalized().is_ok());
    }

    #[test]
    fn legacy_file_without_version_or_sections_loads_with_defaults() {
        // As written before schema_version existed, with whole sections and
        // individual fields missing.
        let text = r#"{"name":"old","state":{"control_room":{"dim":true},"main":{}}}"#;
        let p = parse_preset("old", text);
        assert!(p.is_ok(), "{p:?}");
        let p = p.unwrap_or_else(|_| unreachable!());
        assert!(p.state.control_room.dim);
        assert_eq!(p.state.control_room.phones_db, 0.0);
        assert_eq!(
            p.state.mixes.len(),
            7,
            "missing sections come from the default state"
        );
        assert!(p.state.normalized().is_ok());
    }

    #[test]
    fn unknown_fields_from_newer_minor_versions_are_ignored() {
        let text = r#"{"schema_version":1,"name":"n","future_field":42,
                       "state":{"main":{"db":-3,"future_knob":1}}}"#;
        let p = parse_preset("n", text);
        assert!(p.is_ok(), "{p:?}");
        assert_eq!(p.map(|p| p.state.main.db).ok(), Some(-3.0));
    }

    #[test]
    fn newer_major_format_is_refused_clearly() {
        let text = format!(
            r#"{{"schema_version":{},"name":"x","state":{{}}}}"#,
            PRESET_SCHEMA_VERSION + 1
        );
        let err = parse_preset("x", &text)
            .map(|_| ())
            .unwrap_err()
            .to_string();
        assert!(err.contains("update cuemix-web"), "{err}");
    }

    /// Regenerate the fixture only when deliberately introducing a new format
    /// (then add preset-v3.json and keep v1/v2): `cargo test write_v2_fixture -- --ignored`.
    #[test]
    #[ignore]
    fn write_v2_fixture() {
        let mut s = MotuState::default();
        for p in [
            Param::Mono { on: true },
            Param::MainVol { db: -8.0 },
            Param::MixVol {
                bus: 0,
                ch: 0,
                gain: 0.5,
            },
            Param::InputEqGain {
                ch: 1,
                band: 2,
                db: 4.0,
            },
            Param::CompMakeup { ch: 0, gain: 2.0 },
            Param::GateBypass { ch: 1, on: false },
            Param::ReverbDecay { value: 40.0 },
        ] {
            let _ = s.apply(&p);
        }
        let preset = Preset {
            schema_version: PRESET_SCHEMA_VERSION,
            name: "Live set".into(),
            state: s,
        };
        let json = serde_json::to_string_pretty(&preset).unwrap_or_default();
        std::fs::write(
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/preset-v2.json"),
            json + "\n",
        )
        .unwrap_or_else(|e| panic!("{e}"));
    }

    #[test]
    fn hostile_names_never_leave_the_directory() {
        let store = PresetStore::new("presets");
        for bad in [
            "..",
            "../x",
            "..\\x",
            "a/../b",
            "/etc/passwd",
            "C:\\x",
            "a\0b",
            "a\nb",
            "a\r\nb",
            "a\tb",
            "\u{202e}gnp.exe",
            "a\u{ff0f}b",
            "a\u{2215}b",
            "\u{ff0e}\u{ff0e}",
            "nam\u{e9}",
            "a:b",
            "a*b",
            "a?b",
            "a|b",
            "a\"b",
            "a<b>",
            "trailing ",
            " leading",
            "~root/$HOME",
            "%2e%2e",
            "x.json/..",
        ] {
            assert!(validate_name(bad).is_err(), "{bad:?}");
            assert!(store.path(bad).is_err(), "{bad:?}");
        }
        for ok in ["a..b", "v1.2", "A B-c_d.e"] {
            let p = store.path(ok).unwrap();
            assert_eq!(p.parent(), Some(Path::new("presets")), "{ok}");
        }
        assert!(validate_name(&"x".repeat(64)).is_ok());
        assert!(validate_name(&"x".repeat(65)).is_err());
    }

    #[tokio::test]
    async fn labels_read_back_from_disk_are_validated() {
        use crate::test_tmp::test_dir;
        let dir = test_dir("labels", "hostile");
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let file = dir.join("labels.json");
        let text = r##"{"channels":{
            "0":{"name":"Kick","color":"#06B6D4"},
            "1":{"name":"Snare","color":"url(http://x.example/a)"},
            "2":{"name":"Hat\u202e","color":null},
            "3":{"name":"","color":null},
            "4":{"name":"Bass","color":"red;background:url(x)"}}}"##;
        tokio::fs::write(&file, text).await.unwrap();
        let l = load_labels(&file).await.unwrap();
        assert_eq!(l.channels.keys().copied().collect::<Vec<_>>(), vec![0]);
        tokio::fs::write(&file, "{{{ not json").await.unwrap();
        assert!(load_labels(&file).await.is_err());
        let _ = tokio::fs::remove_dir_all(dir).await;
    }

    #[tokio::test]
    async fn only_a_missing_path_reads_as_empty() {
        let dir = test_dir("test", "unreadable");
        std::fs::create_dir_all(dir.join(SIMPLE_HIDDEN_FILE)).unwrap();
        std::fs::write(dir.join("plain"), "x").unwrap();
        assert!(PresetStore::new(dir.join("plain")).list().await.is_err());
        assert!(PresetStore::new(&*dir).load_hidden().await.is_err());
        assert!(load_labels(&dir).await.is_err());
    }

    #[test]
    fn a_preset_takes_the_name_of_its_file() {
        let st = MotuState::new(crate::state::Topology::default());
        let text = serde_json::json!({
            "schema_version": PRESET_SCHEMA_VERSION,
            "name": "inner",
            "state": st,
        })
        .to_string();
        assert_eq!(parse_preset("outer", &text).unwrap().name, "outer");
    }
}
