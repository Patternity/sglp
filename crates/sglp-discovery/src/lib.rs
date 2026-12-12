//! Experimental per-user provider registry and opt-in local process activation.
#![forbid(unsafe_code)]

use std::{
    env, fs,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    net::SocketAddrV4,
    path::{Path, PathBuf},
    time::Duration,
};

use fs2::FileExt;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sglp_core::{Token, VERSION};
use sglp_transport::{invalid, loopback};
use tokio::{
    net::TcpStream,
    process::Command,
    time::{sleep, timeout},
};

const MAX_RECORD: u64 = 16 * 1024;
const POLL: Duration = Duration::from_millis(40);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Provider {
    pub id: String,
    pub versions: Vec<u8>,
    pub endpoint: SocketAddrV4,
    pub executable: PathBuf,
}

impl Provider {
    fn validate(&self) -> io::Result<()> {
        validate_id(&self.id)?;
        loopback(self.endpoint)?;
        if self.endpoint.port() == 0
            || !self.executable.is_absolute()
            || self.versions.is_empty()
            || self.versions.contains(&0)
            || self
                .versions
                .iter()
                .enumerate()
                .any(|(index, version)| self.versions[..index].contains(version))
        {
            return Err(invalid("invalid provider registration"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Selection {
    pub provider_id: String,
    pub allow_activation: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SelectionRecord {
    provider_id: String,
    allow_activation: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    approved_provider: Option<Provider>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LaunchOrigin {
    Manual,
    SystemStartup,
    GameActivation,
}

impl LaunchOrigin {
    pub fn from_environment() -> Self {
        match env::var("SGLP_LAUNCH_ORIGIN").as_deref() {
            Ok("game") => Self::GameActivation,
            Ok("startup") => Self::SystemStartup,
            _ => Self::Manual,
        }
    }
}

/// Host-provisioned credentials, indexed by trusted provider ID.
pub trait Credentials {
    fn token_for(&self, provider: &Provider) -> io::Result<Token>;
}

/// Read a token provisioned out of band in a user-only file.
pub fn read_token_file(path: &Path) -> io::Result<Token> {
    verify_private(path, false)?;
    let mut bytes = String::new();
    File::open(path)?.take(67).read_to_string(&mut bytes)?;
    let token = bytes
        .strip_suffix("\r\n")
        .or_else(|| bytes.strip_suffix('\n'))
        .unwrap_or(&bytes);
    Token::new(token.to_owned()).map_err(|_| invalid("invalid credential file"))
}

#[derive(Debug)]
pub enum ActivationError {
    NoProvider,
    UnsupportedVersion,
    PermissionDenied,
    NotInstalled,
    TimedOut,
    ProviderExited,
    Io(io::Error),
}

impl std::fmt::Display for ActivationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => error.fmt(formatter),
            error => write!(formatter, "{error:?}"),
        }
    }
}

impl std::error::Error for ActivationError {}

impl From<io::Error> for ActivationError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Clone, Debug)]
pub struct Registry {
    root: PathBuf,
}

impl Registry {
    /// Opens a registry located beneath a trusted per-user directory.
    pub fn new(root: impl Into<PathBuf>) -> io::Result<Self> {
        let root = root.into();
        if !root.is_absolute() {
            return Err(invalid("registry path must be absolute"));
        }
        private_directory(&root)?;
        private_directory(&root.join("providers"))?;
        Ok(Self { root })
    }

    pub fn user() -> io::Result<Self> {
        Self::new(default_root()?)
    }

    pub fn register(&self, mut provider: Provider) -> io::Result<()> {
        provider.validate()?;
        provider.executable = verified_executable(&provider.executable)?;
        self.write(&self.provider_path(&provider.id), &provider)
    }

    pub fn select(&self, selection: &Selection) -> io::Result<()> {
        let provider = self.provider(&selection.provider_id)?;
        let record = SelectionRecord {
            provider_id: selection.provider_id.clone(),
            allow_activation: selection.allow_activation,
            approved_provider: selection.allow_activation.then_some(provider),
        };
        self.write(&self.root.join("selection.json"), &record)
    }

    pub fn provider(&self, id: &str) -> io::Result<Provider> {
        validate_id(id)?;
        let provider: Provider = self.read(&self.provider_path(id))?;
        provider.validate()?;
        if provider.id != id {
            return Err(invalid("provider ID does not match registration filename"));
        }
        Ok(provider)
    }

    pub fn providers(&self) -> io::Result<Vec<Provider>> {
        let mut providers = Vec::new();
        for entry in fs::read_dir(self.root.join("providers"))? {
            let path = entry?.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                let id = path
                    .file_stem()
                    .and_then(|id| id.to_str())
                    .ok_or_else(|| invalid("invalid provider filename"))?;
                providers.push(self.provider(id)?);
            }
        }
        providers.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        Ok(providers)
    }

    pub fn selected(&self) -> io::Result<(Selection, Provider)> {
        let record: SelectionRecord = self.read(&self.root.join("selection.json"))?;
        let provider = self.provider(&record.provider_id)?;
        let selection = Selection {
            provider_id: record.provider_id,
            allow_activation: record.allow_activation
                && record.approved_provider.as_ref() == Some(&provider),
        };
        Ok((selection, provider))
    }

    /// Recheck that the provider is still selected before resolving its credential.
    pub fn credential_for(
        &self,
        provider: &Provider,
        credentials: &impl Credentials,
    ) -> io::Result<Token> {
        if self.selected()?.1 != *provider {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "provider selection changed",
            ));
        }
        let token = credentials.token_for(provider)?;
        Token::new(token.expose_secret().to_owned())
            .map_err(|_| invalid("invalid provider credential"))
    }

    /// Returns when the selected endpoint accepts TCP. Authentication is a separate step.
    pub async fn ready(&self, budget: Duration) -> Result<Provider, ActivationError> {
        timeout(budget, self.activate())
            .await
            .map_err(|_| ActivationError::TimedOut)?
    }

    async fn activate(&self) -> Result<Provider, ActivationError> {
        let (selection, provider) = self.resolve()?;
        if reachable(provider.endpoint).await {
            return Ok(provider);
        }
        if !selection.allow_activation {
            return Err(ActivationError::PermissionDenied);
        }
        let lock_path = self.root.join(format!("{}.lock", provider.id));
        let lock = open_lock(&lock_path)?;
        loop {
            match FileExt::try_lock_exclusive(&lock) {
                Ok(()) => break,
                Err(error)
                    if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
                {
                    sleep(POLL).await
                }
                Err(error) => return Err(error.into()),
            }
        }
        let (selected, current) = self.resolve()?;
        if selected != selection || current != provider {
            return Err(ActivationError::PermissionDenied);
        }
        if reachable(current.endpoint).await {
            return Ok(current);
        }
        let executable = verified_executable(&current.executable).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                ActivationError::NotInstalled
            } else {
                ActivationError::Io(error)
            }
        })?;
        if executable != current.executable {
            return Err(ActivationError::PermissionDenied);
        }
        let mut command = Command::new(executable);
        command.env_clear();
        for name in [
            "HOME",
            "USER",
            "LOGNAME",
            "PATH",
            "LANG",
            "LC_ALL",
            "TMP",
            "TEMP",
            "TMPDIR",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "XDG_RUNTIME_DIR",
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "XAUTHORITY",
            "DBUS_SESSION_BUS_ADDRESS",
            "SystemRoot",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
        ] {
            if let Some(value) = env::var_os(name) {
                command.env(name, value);
            }
        }
        command
            .env("SGLP_LAUNCH_ORIGIN", "game")
            .env("SGLP_ENDPOINT", current.endpoint.to_string())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = command.spawn()?;
        loop {
            if reachable(current.endpoint).await {
                return Ok(current);
            }
            if child.try_wait()?.is_some() {
                return Err(ActivationError::ProviderExited);
            }
            sleep(POLL).await;
        }
    }

    fn resolve(&self) -> Result<(Selection, Provider), ActivationError> {
        let (selection, provider) = self.selected().map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                ActivationError::NoProvider
            } else {
                ActivationError::Io(error)
            }
        })?;
        if !provider.versions.contains(&VERSION) {
            return Err(ActivationError::UnsupportedVersion);
        }
        Ok((selection, provider))
    }

    fn provider_path(&self, id: &str) -> PathBuf {
        self.root.join("providers").join(format!("{id}.json"))
    }

    fn read<T: DeserializeOwned>(&self, path: &Path) -> io::Result<T> {
        verify_private(&self.root, true)?;
        verify_private(path.parent().expect("registry file has a parent"), true)?;
        verify_private(path, false)?;
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_RECORD + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(invalid("record exceeds the size limit"));
        }
        sglp_core::parse_control_object(&bytes).map_err(invalid)
    }

    fn write(&self, path: &Path, value: &impl Serialize) -> io::Result<()> {
        match verify_private(path, false) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let bytes = serde_json::to_vec_pretty(value).map_err(invalid)?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(invalid("record exceeds the size limit"));
        }
        let parent = path.parent().expect("registry file has a parent");
        verify_private(parent, true)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(path).map_err(|error| error.error)?;
        Ok(())
    }
}

fn validate_id(id: &str) -> io::Result<()> {
    let alphanumeric = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    if id.len() <= 64
        && id.bytes().next().is_some_and(alphanumeric)
        && id
            .bytes()
            .all(|byte| alphanumeric(byte) || matches!(byte, b'.' | b'-' | b'_'))
        && !matches!(
            id.split('.').next().unwrap(),
            "con"
                | "prn"
                | "aux"
                | "nul"
                | "com1"
                | "com2"
                | "com3"
                | "com4"
                | "com5"
                | "com6"
                | "com7"
                | "com8"
                | "com9"
                | "lpt1"
                | "lpt2"
                | "lpt3"
                | "lpt4"
                | "lpt5"
                | "lpt6"
                | "lpt7"
                | "lpt8"
                | "lpt9"
        )
    {
        Ok(())
    } else {
        Err(invalid("invalid provider ID"))
    }
}

fn verified_executable(path: &Path) -> io::Result<PathBuf> {
    let canonical = path.canonicalize()?;
    let metadata = canonical.metadata()?;
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    };
    #[cfg(windows)]
    let executable = canonical
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
    #[cfg(not(any(windows, unix)))]
    let executable = true;
    if !metadata.is_file() || !executable {
        return Err(invalid("registered path must be a local executable file"));
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(canonical.components().next(), Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return Err(invalid("register a local disk executable"));
        }
    }
    Ok(canonical)
}

fn private_directory(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    verify_private(path, true)
}

fn verify_private(path: &Path, directory: bool) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    let correct_type = if directory {
        metadata.is_dir()
    } else {
        metadata.is_file()
    };
    #[cfg(unix)]
    let private = {
        use std::os::unix::fs::MetadataExt;
        metadata.uid() == rustix::process::geteuid().as_raw() && metadata.mode() & 0o077 == 0
    };
    #[cfg(not(unix))]
    let private = true;
    if !correct_type || !private {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "registry path must be private",
        ));
    }
    Ok(())
}

fn open_lock(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(file) => Ok(file),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            verify_private(path, false)?;
            OpenOptions::new().read(true).write(true).open(path)
        }
        Err(error) => Err(error),
    }
}

async fn reachable(endpoint: SocketAddrV4) -> bool {
    timeout(Duration::from_millis(100), TcpStream::connect(endpoint))
        .await
        .is_ok_and(|connect| connect.is_ok())
}

fn default_root() -> io::Result<PathBuf> {
    let environment = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let root = if cfg!(windows) {
        environment("LOCALAPPDATA").map(|path| path.join("SGLP"))
    } else if cfg!(target_os = "macos") {
        environment("HOME").map(|path| path.join("Library/Application Support/SGLP"))
    } else {
        environment("XDG_CONFIG_HOME")
            .or_else(|| environment("HOME").map(|path| path.join(".config")))
            .map(|path| path.join("sglp"))
    };
    root.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "per-user configuration directory unavailable",
        )
    })
}
