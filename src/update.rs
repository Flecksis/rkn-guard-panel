use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use std::{
    ffi::OsStr,
    fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, Instant},
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const CHECK: &str = include_str!("update/check.ps1");
const DOWNLOAD: &str = include_str!("update/download.ps1");
const REPLACE: &str = include_str!("update/replace.ps1");

#[derive(Deserialize)]
pub struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
    size: u64,
}

pub struct Update {
    pub tag: String,
    sha256: String,
    size: u64,
}

pub enum Check {
    Current,
    Missing,
    NoAsset(String),
    Available(Update),
}

fn version(tag: &str) -> Option<[u32; 3]> {
    let mut parts = tag.strip_prefix('v').unwrap_or(tag).split('.');
    let number = |part: &str| {
        (!part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
            .then(|| part.parse().ok())
            .flatten()
    };
    let numbers = [
        number(parts.next()?)?,
        number(parts.next()?)?,
        number(parts.next()?)?,
    ];
    parts.next().is_none().then_some(numbers)
}

fn evaluate(release: Release) -> Result<Check> {
    let remote = version(&release.tag_name).context("Неверный тег релиза GitHub")?;
    let local = version(VERSION).context("Неверная версия приложения")?;
    if remote <= local {
        return Ok(Check::Current);
    }
    let Some(asset) = release
        .assets
        .iter()
        .find(|asset| asset.name == "rkn-guard-panel.exe")
    else {
        return Ok(Check::NoAsset(release.tag_name));
    };
    let sha256 = asset
        .digest
        .as_deref()
        .and_then(|value| value.strip_prefix("sha256:"))
        .filter(|hash| hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()));
    let Some(hash) = sha256 else {
        return Ok(Check::NoAsset(release.tag_name));
    };
    ensure!(
        (1..=128 * 1024 * 1024).contains(&asset.size),
        "Недопустимый размер EXE"
    );
    Ok(Check::Available(Update {
        tag: release.tag_name,
        sha256: hash.into(),
        size: asset.size,
    }))
}

fn powershell(script: &str) -> Result<Command> {
    let root = std::env::var_os("SystemRoot").context("Не найден каталог Windows")?;
    let executable = PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let encoded = STANDARD.encode(
        script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let mut cmd = Command::new(executable);
    cmd.args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded]);
    cmd.creation_flags(0x0800_0000);
    Ok(cmd)
}

fn run(cmd: &mut Command) -> Result<Vec<u8>> {
    let output = cmd
        .output()
        .context("Не удалось запустить обновление Windows PowerShell")?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output.stdout)
}

pub fn check() -> Result<Check> {
    let raw = run(&mut powershell(CHECK)?)?;
    let release: Option<Release> =
        serde_json::from_slice(&raw).context("Не удалось прочитать ответ GitHub")?;
    release
        .map(evaluate)
        .transpose()
        .map(|value| value.unwrap_or(Check::Missing))
}

pub struct Staged {
    directory: PathBuf,
    target: PathBuf,
    sha256: String,
    handed_off: bool,
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.handed_off {
            let _ = fs::remove_file(self.directory.join("new.exe"));
            let _ = fs::remove_dir(&self.directory);
        }
    }
}

impl Staged {
    pub fn launch(mut self) -> Result<()> {
        powershell(REPLACE)?
            .env("RKN_UPDATE_DIR", &self.directory)
            .env("RKN_UPDATE_TARGET", &self.target)
            .env("RKN_UPDATE_SHA256", &self.sha256)
            .env("RKN_UPDATE_PID", std::process::id().to_string())
            .spawn()
            .context("Не удалось запустить замену EXE")?;
        self.handed_off = true;
        Ok(())
    }
}

pub fn download(update: Update) -> Result<Staged> {
    let target = std::env::current_exe()?;
    let parent = target.parent().context("Не найден каталог приложения")?;
    let directory = parent.join(format!(".rkn-update-{:016x}", rand::random::<u64>()));
    fs::create_dir(&directory).context("Нет доступа на запись в каталог EXE")?;
    let staged = Staged {
        directory,
        target,
        sha256: update.sha256,
        handed_off: false,
    };
    let url = format!(
        "https://github.com/Flecksis/rkn-guard-panel/releases/download/{}/rkn-guard-panel.exe",
        update.tag
    );
    run(powershell(DOWNLOAD)?
        .env("RKN_UPDATE_URL", url)
        .env("RKN_UPDATE_FILE", staged.directory.join("new.exe"))
        .env("RKN_UPDATE_SHA256", &staged.sha256)
        .env("RKN_UPDATE_SIZE", update.size.to_string()))?;
    Ok(staged)
}

pub fn take_error(executable: &Path) -> Option<String> {
    let name = executable
        .file_name()
        .unwrap_or(OsStr::new("rkn-guard-panel.exe"));
    let mut error_name = name.to_os_string();
    error_name.push(".update-error");
    let path = executable.with_file_name(error_name);
    let error = fs::read_to_string(&path).ok()?;
    let _ = fs::remove_file(path);
    Some(error)
}

enum State {
    Checking(Receiver<Result<Check>>, Option<Update>),
    Checked(Check),
    Downloading(Receiver<Result<Staged>>),
    Ready(Staged),
    Failed(String),
    Restart,
}

const CHECK_INTERVAL: Duration = Duration::from_secs(120);

pub struct Updater {
    state: State,
    next_check: Instant,
}

impl Updater {
    pub fn start() -> Self {
        let state = if let Some(error) = std::env::current_exe()
            .ok()
            .and_then(|path| take_error(&path))
        {
            State::Failed(error)
        } else {
            State::Checking(background(check), None)
        };
        Self {
            state,
            next_check: Instant::now() + CHECK_INTERVAL,
        }
    }

    pub fn available(&self) -> Option<&str> {
        match &self.state {
            State::Checked(Check::Available(update)) | State::Checking(_, Some(update)) => {
                Some(&update.tag)
            }
            _ => None,
        }
    }

    fn due(&self, now: Instant) -> bool {
        now >= self.next_check && matches!(self.state, State::Checked(_) | State::Failed(_))
    }

    fn begin_check(&mut self, now: Instant) {
        let previous = match std::mem::replace(&mut self.state, State::Restart) {
            State::Checked(Check::Available(update)) => Some(update),
            _ => None,
        };
        self.next_check = now + CHECK_INTERVAL;
        self.state = State::Checking(background(check), previous);
    }

    pub fn show(&mut self, ui: &mut egui::Ui, busy: bool) {
        ui.label(egui::RichText::new(format!("Панель {VERSION}")).strong());
        let (status, button) = match &self.state {
            State::Checking(..) => ("Проверяем GitHub…".into(), None),
            State::Downloading(_) => ("Скачиваем и проверяем EXE…".into(), None),
            State::Ready(_) => ("Ждём завершения операции на сервере…".into(), None),
            State::Restart => ("Перезапускаем панель…".into(), None),
            State::Checked(Check::Current) => ("Актуальная версия".into(), Some("Проверить")),
            State::Checked(Check::Missing) => ("Релиз пока недоступен".into(), Some("Проверить")),
            State::Checked(Check::NoAsset(tag)) => {
                (format!("{tag} без EXE или SHA-256"), Some("Проверить"))
            }
            State::Checked(Check::Available(update)) => {
                (format!("Доступна {}", update.tag), Some("Обновить"))
            }
            State::Failed(error) => {
                ui.label(egui::RichText::new("Ошибка обновления").color(egui::Color32::LIGHT_RED))
                    .on_hover_text(error);
                ("".into(), Some("Повторить"))
            }
        };
        if !status.is_empty() {
            ui.label(status);
        }
        if let Some(label) = button {
            let blocked = busy && matches!(self.state, State::Checked(Check::Available(_)));
            if ui
                .add_enabled(!blocked, egui::Button::new(label))
                .on_disabled_hover_text("Дождитесь завершения операции на сервере")
                .clicked()
            {
                self.state = match std::mem::replace(&mut self.state, State::Restart) {
                    State::Checked(Check::Available(update)) => {
                        State::Downloading(background(move || download(update)))
                    }
                    _ => {
                        self.begin_check(Instant::now());
                        return;
                    }
                };
            }
        } else if !matches!(self.state, State::Restart) {
            ui.spinner();
        }
    }

    pub(crate) fn poll(&mut self, ctx: &egui::Context, busy: bool) {
        let now = Instant::now();
        if self.due(now) {
            self.begin_check(now);
        }
        match &mut self.state {
            State::Checking(receiver, previous) => {
                if let Some(result) = received(receiver) {
                    self.state = match result {
                        Ok(check) => State::Checked(check),
                        Err(err) => match previous.take() {
                            Some(update) => State::Checked(Check::Available(update)),
                            None => State::Failed(format!("{err:#}")),
                        },
                    };
                }
            }
            State::Downloading(receiver) => {
                if let Some(result) = received(receiver) {
                    self.state = match result {
                        Ok(staged) => State::Ready(staged),
                        Err(err) => State::Failed(format!("{err:#}")),
                    };
                }
            }
            State::Ready(_) if !busy => {
                if let State::Ready(staged) = std::mem::replace(&mut self.state, State::Restart) {
                    match staged.launch() {
                        Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                        Err(err) => self.state = State::Failed(format!("{err:#}")),
                    }
                }
            }
            _ => {}
        }
    }
}

fn background<T: Send + 'static>(
    task: impl FnOnce() -> Result<T> + Send + 'static,
) -> Receiver<Result<T>> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let _ = send.send(task());
    });
    receive
}

fn received<T>(receiver: &Receiver<Result<T>>) -> Option<Result<T>> {
    match receiver.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => {
            Some(Err(anyhow::anyhow!("Проверка обновлений прервалась")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periodic_check_keeps_badge_and_never_overlaps_download() {
        let now = Instant::now();
        let mut updater = Updater {
            state: State::Checked(Check::Current),
            next_check: now + CHECK_INTERVAL,
        };
        assert!(!updater.due(now + Duration::from_secs(119)));
        assert!(updater.due(now + Duration::from_secs(120)));
        let (tx, rx) = mpsc::channel();
        updater.state = State::Checking(
            rx,
            Some(Update {
                tag: "v1.2.3".into(),
                sha256: String::new(),
                size: 1,
            }),
        );
        assert_eq!(updater.available(), Some("v1.2.3"));
        assert!(!updater.due(now + CHECK_INTERVAL));
        tx.send(Err(anyhow::anyhow!("offline"))).unwrap();
        updater.poll(&egui::Context::default(), false);
        assert_eq!(updater.available(), Some("v1.2.3"));
        updater.state = State::Downloading(mpsc::channel().1);
        assert!(!updater.due(now + CHECK_INTERVAL));
    }

    #[test]
    fn сверка_версии_и_файла_релиза() -> Result<()> {
        assert_eq!(version("v1.10.0"), Some([1, 10, 0]));
        assert!(version("v1.0.0-beta").is_none());
        assert!(version("v1.0.0/../../file").is_none());
        assert!(matches!(
            evaluate(Release {
                tag_name: VERSION.into(),
                assets: vec![]
            })?,
            Check::Current
        ));
        assert!(matches!(
            evaluate(Release {
                tag_name: "v99.0.0".into(),
                assets: vec![]
            })?,
            Check::NoAsset(_)
        ));
        let asset = Asset {
            name: "rkn-guard-panel.exe".into(),
            digest: Some(format!("sha256:{}", "a".repeat(64))),
            size: 500,
        };
        assert!(matches!(
            evaluate(Release {
                tag_name: "v99.0.0".into(),
                assets: vec![asset]
            })?,
            Check::Available(_)
        ));
        Ok(())
    }
}
