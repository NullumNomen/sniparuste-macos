use crate::{hotkey, kv};
use crate::lang::{tr, trf, Language};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dim {
    Always,
    Never,
}

/// Held while dragging to pin an area directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Super {
    Off,
    Command,
    Option,
    Control,
}

impl Super {
    /// With the names used in the config file.
    pub const ALL: [(Super, &str); 4] =
        [(Super::Off, "off"), (Super::Option, "option"), (Super::Control, "control"), (Super::Command, "command")];

    /// On a Mac, Command-click and Control-click are needed too often.
    const DEFAULT: Super = Super::Option;

    /// The name to show.
    pub fn name(self) -> &'static str {
        match self {
            Super::Off => tr("关闭", "Off"),
            Super::Command => "⌘ Command",
            Super::Option => "⌥ Option",
            Super::Control => "⌃ Control",
        }
    }

    /// The modifier bit, as in `hotkey::Combo`.
    pub fn bit(self) -> u32 {
        match self {
            Super::Off => 0,
            Super::Option => hotkey::OPTION,
            Super::Control => hotkey::CONTROL,
            Super::Command => hotkey::COMMAND,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub snip_hotkey: String,
    pub pin_hotkey: String,
    pub super_key: Super,
    pub snap: bool,
    pub dim: Dim,
    pub save_dir: String,
    pub pin_border: bool,
    pub pin_shadow: bool,
    pub restore_pins: bool,
    /// Folder names of the plugins that are turned off.
    pub plugins_off: Vec<String>,
    pub language: Language,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            snip_hotkey: "Ctrl+Option+A".into(),
            pin_hotkey: "Ctrl+Option+V".into(),
            super_key: Super::DEFAULT,
            snap: true,
            dim: Dim::Always,
            save_dir: String::new(),
            pin_border: true,
            pin_shadow: true,
            restore_pins: true,
            plugins_off: Vec::new(),
            language: Language::Auto,
        }
    }
}

/// Missing values keep their defaults and unknown ones are ignored.
fn parse(text: &str) -> Result<Config, kv::Error> {
    let mut c = Config::default();
    if let Some(s) = kv::parse(text)?.first() {
        s.string("snip_hotkey", &mut c.snip_hotkey)?;
        s.string("pin_hotkey", &mut c.pin_hotkey)?;
        s.choice("super_key", &Super::ALL, &mut c.super_key)?;
        s.plain("snap", &mut c.snap)?;
        // "auto" comes from early versions.
        s.choice("dim", &[(Dim::Always, "always"), (Dim::Never, "never"), (Dim::Always, "auto")], &mut c.dim)?;
        s.string("save_dir", &mut c.save_dir)?;
        s.plain("pin_border", &mut c.pin_border)?;
        s.plain("pin_shadow", &mut c.pin_shadow)?;
        s.plain("restore_pins", &mut c.restore_pins)?;
        let mut off = String::new();
        s.string("plugins_off", &mut off)?;
        c.plugins_off = off.split('/').filter(|p| !p.is_empty()).map(String::from).collect();
        s.choice("language", &Language::ALL.map(|l| (l.0, l.1)), &mut c.language)?;
    }
    Ok(c)
}

/// The config file, with comments, for the given values.
fn render(c: &Config) -> String {
    let q = kv::quoted;
    let dim = if c.dim == Dim::Always { "always" } else { "never" };
    let super_key = Super::ALL.iter().find(|k| k.0 == c.super_key).map_or("off", |k| k.1);
    let super_keys = Super::ALL.map(|k| k.1).join(" / ");
    let language = Language::ALL.iter().find(|l| l.0 == c.language).map_or("auto", |l| l.1);
    format!(
        r#"# 由 Sniparuste 的“设置”窗口生成，请在那里修改。

# 截图热键
snip_hotkey = {}

# 把剪贴板里的图片贴到屏幕上
pin_hotkey = {}

# 按住这个键拖动鼠标，直接截图并贴图：{super_keys}
super_key = "{super_key}"

# 截图时是否自动识别窗口和边框
snap = {}

# 截图时是否让选区外变暗：
#   always = 变暗
#   never  = 不变暗，只画边框
dim = "{dim}"

# 保存目录，留空表示 图片/Sniparuste
save_dir = {}

# 贴图是否带 1 像素边框
pin_border = {}

# 贴图四周是否带发光阴影
pin_shadow = {}

# 启动时恢复上次的贴图（贴图会以 PNG 保存在本机，不加密）
restore_pins = {}

# 已关闭的插件（文件夹名，用 / 分隔）
plugins_off = {}

# 界面语言：auto（跟随系统）/ zh / en
language = "{language}"
"#,
        q(&c.snip_hotkey),
        q(&c.pin_hotkey),
        c.snap,
        q(&c.save_dir),
        c.pin_border,
        c.pin_shadow,
        c.restore_pins,
        q(&c.plugins_off.join("/")) // not allowed in file names
    )
}

fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_else(std::env::temp_dir)
}

/// Settings, pins and plugins.
pub fn support_dir() -> PathBuf {
    home().join("Library/Application Support/Sniparuste")
}

fn path() -> PathBuf {
    support_dir().join("config.toml")
}

pub fn log_path() -> PathBuf {
    home().join("Library/Logs/Sniparuste/sniparuste.log")
}

/// Where pins are kept between runs.
pub fn pins_dir() -> PathBuf {
    support_dir().join("pins")
}

impl Config {
    /// Loads the config, writing a commented default on first run. A broken
    /// file yields the defaults together with the message to show.
    pub fn load() -> (Config, Option<String>) {
        let p = path();
        match std::fs::read_to_string(&p) {
            Ok(s) => match parse(&s) {
                Ok(c) => (c, None),
                Err(e) => (Config::default(), Some(trf!(
                    "配置文件有误，已使用默认值：\n{}",
                    "The settings file has an error, so the defaults are used:\n{}",
                    e
                ))),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let c = Config::default();
                let _ = c.store();
                (c, None)
            }
            Err(e) => (Config::default(), Some(trf!(
                "无法读取配置文件，已使用默认值：\n{}",
                "Could not read the settings file, so the defaults are used:\n{}",
                e
            ))),
        }
    }

    /// Writes the file through a temporary one, so it is never left half done.
    pub fn store(&self) -> std::io::Result<()> {
        let p = path();
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = p.with_extension("tmp");
        std::fs::write(&tmp, render(self))?;
        std::fs::rename(&tmp, &p)
    }

    pub fn save_dir(&self) -> PathBuf {
        if self.save_dir.trim().is_empty() {
            home().join("Pictures/Sniparuste")
        } else {
            PathBuf::from(&self.save_dir)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rendered_file_reads_back() {
        let odd = Config {
            snip_hotkey: "F1".into(),
            dim: Dim::Never,
            super_key: Super::Off,
            snap: false,
            save_dir: r#"/Volumes/截图's "new" \u0041"#.into(),
            pin_border: false,
            pin_shadow: false,
            restore_pins: false,
            plugins_off: vec!["ocr-macos".into(), "a, b's 插件".into()],
            language: Language::En,
            ..Config::default()
        };
        let keys = Super::ALL.map(|k| Config { super_key: k.0, ..Config::default() });
        let languages = Language::ALL.map(|l| Config { language: l.0, ..Config::default() });
        for c in keys.into_iter().chain(languages).chain([Config::default(), odd]) {
            assert_eq!(parse(&render(&c)).unwrap(), c);
        }
    }

    #[test]
    fn partial_config_is_accepted() {
        let c = parse("dim = \"never\"").unwrap();
        assert_eq!(c.dim, Dim::Never);
        assert_eq!(c.snip_hotkey, Config::default().snip_hotkey);
        assert_eq!(c.language, Language::Auto);
        assert!(parse("dim = \"maybe\"").is_err() && parse("snap = 1").is_err());
        let c = parse("dim = \"auto\"").unwrap();
        assert_eq!(c.dim, Dim::Always);
    }
}
