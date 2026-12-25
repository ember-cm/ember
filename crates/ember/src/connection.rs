use std::fmt::Write as _;
use std::io::{Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::thread::JoinHandle;

use ember_protocol::{
    Decoder, Failure, Frame, Hello, Kind, PROTOCOL, Reply, Request, encode, from_body, to_body,
};
use sha2::{Digest, Sha256};

const NEED: &str = "ember-need ";
const UNSUPPORTED: &str = "ember-unsupported ";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Build {
    Plain,
    Modules,
}

impl Build {
    fn file(self) -> &'static str {
        match self {
            Self::Plain => "ember-agent",
            Self::Modules => "ember-agent-wasm",
        }
    }
}

#[derive(Clone, Debug)]
pub struct AgentBinary {
    pub arch: String,
    pub hash: String,
    pub path: PathBuf,
    pub build: Build,
}

#[derive(Clone, Debug, Default)]
pub struct Agents {
    binaries: Vec<AgentBinary>,
}

impl Agents {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let mut binaries = Vec::new();
        for build in [Build::Plain, Build::Modules] {
            for arch in ["x86_64", "aarch64"] {
                let file = build.file();
                let named = dir.join(format!("{file}-{arch}"));
                let path = if named.is_file() {
                    named
                } else if arch == std::env::consts::ARCH && dir.join(file).is_file() {
                    dir.join(file)
                } else {
                    continue;
                };
                let bytes = std::fs::read(&path)
                    .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
                binaries.push(AgentBinary {
                    arch: arch.to_owned(),
                    hash: hash(&bytes),
                    path,
                    build,
                });
            }
        }
        if !binaries.iter().any(|binary| binary.build == Build::Plain) {
            return Err(format!("no agent binaries in `{}`", dir.display()));
        }
        Ok(Self { binaries })
    }

    fn of(&self, build: Build) -> impl Iterator<Item = &AgentBinary> {
        self.binaries
            .iter()
            .filter(move |binary| binary.build == build)
    }

    fn for_arch(&self, arch: &str, build: Build) -> Option<&AgentBinary> {
        self.of(build).find(|binary| binary.arch == arch)
    }

    fn built(&self, hash: &str) -> Option<&AgentBinary> {
        self.binaries.iter().find(|binary| binary.hash == hash)
    }

    fn architectures(&self, build: Build) -> String {
        self.of(build)
            .map(|binary| binary.arch.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Via {
    #[default]
    Ssh,
    Local,
    Docker,
    Podman,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Become {
    #[default]
    Sudo,
    Doas,
    Su,
}

impl Become {
    pub fn named(value: &ember_model::Value) -> Option<Self> {
        match value {
            ember_model::Value::Str(name) if name == "sudo" => Some(Self::Sudo),
            ember_model::Value::Str(name) if name == "doas" => Some(Self::Doas),
            ember_model::Value::Str(name) if name == "su" => Some(Self::Su),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Sudo => "sudo",
            Self::Doas => "doas",
            Self::Su => "su",
        }
    }

    fn exec(self, user: &str) -> String {
        match self {
            Self::Sudo => format!("exec sudo -n -H -u {user} -- \"$f\""),
            Self::Doas => format!("exec doas -n -u {user} -- \"$f\""),
            Self::Su => format!("{SU_ROOT} exec su -s /bin/sh -c \"exec $f\" {user}"),
        }
    }

    fn script(self, user: &str, body: &str) -> String {
        match self {
            Self::Sudo => format!("sudo -n -H -u {user} -- sh -c '{body}'"),
            Self::Doas => format!("doas -n -u {user} -- sh -c '{body}'"),
            Self::Su => format!("{SU_ROOT} su -s /bin/sh -c '{body}' {user}"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Destination {
    pub name: String,
    pub via: Via,
    pub host: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub options: Vec<String>,
    pub switch: Become,
}

#[derive(Clone, Debug)]
pub enum Transport {
    Ssh(Destination, Sharing),
    Local {
        name: String,
        env: Vec<(String, String)>,
        switch: Become,
    },
    Container {
        name: String,
        engine: &'static str,
        container: String,
        user: Option<String>,
        switch: Become,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sharing {
    theirs: bool,
    persists: bool,
    jump: Option<String>,
    config: Option<String>,
}

impl Sharing {
    fn of(destination: &Destination) -> Self {
        let mut command = Command::new("ssh");
        command.arg("-G");
        if let Some(user) = &destination.user {
            command.arg("-l").arg(user);
        }
        if let Some(port) = destination.port {
            command.arg("-p").arg(port.to_string());
        }
        let config = destination
            .options
            .iter()
            .position(|option| option == "-F")
            .and_then(|index| destination.options.get(index + 1))
            .cloned();
        command.args(&destination.options);
        Self::read(command.arg("--").arg(&destination.host), config)
    }

    fn of_jump(hop: &str, config: Option<&str>) -> Self {
        let mut command = Command::new("ssh");
        command.arg("-G");
        if let Some(config) = config {
            command.arg("-F").arg(config);
        }
        Self::read(command.arg("--").arg(hop), config.map(str::to_owned))
    }

    fn read(command: &mut Command, config: Option<String>) -> Self {
        let output = command
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
            .unwrap_or_default();
        let setting = |key: &str| {
            output.lines().find_map(|line| {
                line.strip_prefix(key)
                    .and_then(|rest| rest.strip_prefix(' '))
            })
        };
        Self {
            theirs: setting("controlmaster").is_some_and(|value| value != "false")
                && setting("controlpath").is_some(),
            persists: setting("controlpersist").is_some_and(|value| value != "no"),
            jump: setting("proxyjump").map(str::to_owned),
            config,
        }
    }
}

pub fn open_jumps<'a>(transports: impl IntoIterator<Item = &'a Transport>) {
    let mut opened: Vec<(&str, Option<&str>)> = Vec::new();
    for transport in transports {
        let Transport::Ssh(_, sharing) = transport else {
            continue;
        };
        let Some(jump) = sharing.jump.as_deref() else {
            continue;
        };
        let key = (jump, sharing.config.as_deref());
        if opened.contains(&key) {
            continue;
        }
        opened.push(key);
        open_jump(jump, sharing.config.as_deref());
    }
}

fn open_jump(jump: &str, config: Option<&str>) {
    let hops: Vec<&str> = jump.split(',').collect();
    let Some((last, before)) = hops.split_last() else {
        return;
    };
    let hop = if last.contains(':') {
        format!("ssh://{last}")
    } else {
        (*last).to_owned()
    };
    let sharing = Sharing::of_jump(&hop, config);
    if !sharing.theirs {
        return;
    }
    let base = || {
        let mut command = Command::new("ssh");
        if let Some(config) = config {
            command.arg("-F").arg(config);
        }
        if !before.is_empty() {
            command.arg("-J").arg(before.join(","));
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    };
    let running = base()
        .args(["-O", "check", "--", &hop])
        .status()
        .is_ok_and(|status| status.success());
    if running {
        return;
    }
    let mut command = base();
    if !sharing.persists {
        command.args(["-o", "ControlPersist=60"]);
    }
    let _ = command.args(["-T", "--", &hop, "true"]).status();
}

impl Transport {
    pub fn to(destination: Destination) -> Self {
        match destination.via {
            Via::Ssh => {
                let sharing = Sharing::of(&destination);
                Self::Ssh(destination, sharing)
            }
            Via::Local => Self::Local {
                name: destination.name,
                env: Vec::new(),
                switch: destination.switch,
            },
            Via::Docker | Via::Podman => Self::Container {
                name: destination.name,
                engine: if destination.via == Via::Docker {
                    "docker"
                } else {
                    "podman"
                },
                container: destination.host,
                user: destination.user,
                switch: destination.switch,
            },
        }
    }

    pub fn becomes(&self) -> Become {
        match self {
            Self::Ssh(destination, _) => destination.switch,
            Self::Local { switch, .. } | Self::Container { switch, .. } => *switch,
        }
    }

    pub fn becoming(&self, method: Become) -> Self {
        let mut transport = self.clone();
        match &mut transport {
            Self::Ssh(destination, _) => destination.switch = method,
            Self::Local { switch, .. } | Self::Container { switch, .. } => *switch = method,
        }
        transport
    }

    fn program(&self) -> &str {
        match self {
            Self::Ssh(..) => "ssh",
            Self::Local { .. } => "sh",
            Self::Container { engine, .. } => engine,
        }
    }

    fn command(&self, remote: &str) -> Command {
        match self {
            Self::Ssh(destination, sharing) => {
                let mut command = ssh(destination, sharing);
                command.arg("--").arg(&destination.host).arg(remote);
                command
            }
            Self::Local { env, .. } => {
                let mut command = Command::new("sh");
                command.arg("-c").arg(remote);
                command.envs(env.iter().map(|(key, value)| (key, value)));
                command
            }
            Self::Container {
                engine,
                container,
                user,
                ..
            } => {
                let mut command = Command::new(engine);
                command.args(["exec", "-i"]);
                if let Some(user) = user {
                    command.arg("--user").arg(user);
                }
                command.arg(container).args(["sh", "-c", remote]);
                command
            }
        }
    }

    pub fn patient(&self, seconds: u64) -> Self {
        match self {
            Self::Ssh(destination, sharing) => {
                let mut destination = destination.clone();
                destination
                    .options
                    .extend(["-o".to_owned(), format!("ConnectTimeout={seconds}")]);
                Self::Ssh(destination, sharing.clone())
            }
            Self::Local { .. } | Self::Container { .. } => self.clone(),
        }
    }

    pub fn end_shared(&self) {
        if let Self::Ssh(destination, sharing) = self {
            let _ = ssh(destination, sharing)
                .args(["-O", "exit", "--", &destination.host])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Ssh(destination, _) if destination.name.is_empty() => &destination.host,
            Self::Ssh(destination, _) => &destination.name,
            Self::Local { name, .. } | Self::Container { name, .. } => name,
        }
    }
}

fn ssh(destination: &Destination, sharing: &Sharing) -> Command {
    let mut command = Command::new("ssh");
    command.arg("-T");
    if let Some(user) = &destination.user {
        command.arg("-l").arg(user);
    }
    if let Some(port) = destination.port {
        command.arg("-p").arg(port.to_string());
    }
    command.args(&destination.options);
    if !sharing.theirs {
        let dir = control_dir();
        let _ = std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir);
        command
            .args(["-o", "ControlMaster=auto"])
            .arg("-o")
            .arg(format!("ControlPath={}/%C", dir.display()));
    }
    if !sharing.theirs || !sharing.persists {
        command.args(["-o", "ControlPersist=60"]);
    }
    command
}

fn control_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map_or_else(std::env::temp_dir, PathBuf::from)
        .join("ember-ssh")
}

const CACHE: &str = "${XDG_CACHE_HOME:-$HOME/.cache}/ember";
const SU_ONLY_ROOT: &str = "su switches users only for root";
const SU_ROOT: &str =
    "[ \"$(id -u)\" = 0 ] || { echo su switches users only for root >&2; exit 3; };";
const SHARED: &str = "/var/cache/ember";

pub fn valid_user(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

fn cache(user: Option<&str>) -> &'static str {
    if user.is_some() { SHARED } else { CACHE }
}

fn start_script(agents: &Agents, user: Option<&str>, method: Become, build: Build) -> String {
    let mut cases = String::new();
    for binary in agents.of(build) {
        let pattern = match binary.arch.as_str() {
            "aarch64" => "aarch64|arm64",
            other => other,
        };
        let _ = write!(cases, "{pattern}) h={};; ", binary.hash);
    }
    let dir = cache(user);
    let run = match user {
        Some(user) => method.exec(user),
        None => "exec \"$f\"".to_owned(),
    };
    format!(
        "sh -c 'a=$(uname -m); case $a in {cases}*) echo {UNSUPPORTED}$a; exit 3;; esac; \
         f={dir}/agent-$h; if [ -x \"$f\" ]; then {run}; fi; echo {NEED}$a; exit 3'"
    )
}

fn upload_script(hash: &str, user: Option<&str>, method: Become) -> String {
    match user {
        None => format!(
            "sh -c 'umask 077; d={CACHE}; mkdir -p \"$d\" && t=$(mktemp \"$d/.agent.XXXXXX\") && \
             {{ cat > \"$t\" && chmod 700 \"$t\" && mv -f \"$t\" \"$d/agent-{hash}\" || {{ rm -f \"$t\"; exit 1; }}; }}'"
        ),
        Some(_) => method.script(
            "root",
            &format!(
                "umask 022; d={SHARED}; mkdir -p \"$d\" && chown 0:0 \"$d\" && chmod 755 \"$d\" && \
                 t=$(mktemp \"$d/.agent.XXXXXX\") && \
                 {{ cat > \"$t\" && chmod 755 \"$t\" && mv -f \"$t\" \"$d/agent-{hash}\" || {{ rm -f \"$t\"; exit 1; }}; }}"
            ),
        ),
    }
}

fn file_upload_script(kind: &str, hash: &str, user: Option<&str>, method: Become) -> String {
    let store = format!(
        "umask 077; d={CACHE}/{kind}; mkdir -p \"$d\" && t=$(mktemp \"$d/.upload.XXXXXX\") && \
         {{ cat > \"$t\" && mv -f \"$t\" \"$d/{hash}\" || {{ rm -f \"$t\"; exit 1; }}; }}"
    );
    match user {
        None => format!("sh -c '{store}'"),
        Some(user) => method.script(user, &store),
    }
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[derive(Debug)]
pub struct Connection {
    child: Child,
    input: ChildStdin,
    output: ChildStdout,
    errors: Option<JoinHandle<String>>,
    decoder: Decoder,
    next: u32,
    pub hello: Hello,
    pub uploaded: bool,
    pub arch: String,
    transport: Transport,
    user: Option<String>,
}

enum Start {
    Ready(Box<Connection>),
    Need(String),
}

impl Connection {
    pub fn open(transport: &Transport, agents: &Agents) -> Result<Self, String> {
        Self::open_as(transport, agents, None, Build::Plain)
    }

    pub fn open_as(
        transport: &Transport,
        agents: &Agents,
        user: Option<&str>,
        build: Build,
    ) -> Result<Self, String> {
        let host = transport.name();
        if let Some(user) = user.filter(|user| !valid_user(user)) {
            return Err(format!("{host}: `{user}` is not a user name"));
        }
        if agents.of(build).next().is_none() {
            return Err(format!(
                "{host}: external modules need the agent build {}-<arch>, and there is none\n  \
                 hint: put it next to ember-agent-<arch>",
                build.file()
            ));
        }
        match start(transport, agents, user, build)? {
            Start::Ready(connection) => Ok(*connection),
            Start::Need(arch) => {
                let binary = agents.for_arch(&arch, build).ok_or_else(|| {
                    format!(
                        "{host}: no {} for `{arch}`; available: {}",
                        build.file(),
                        agents.architectures(build)
                    )
                })?;
                upload(transport, binary, user)?;
                match start(transport, agents, user, build)? {
                    Start::Ready(mut connection) => {
                        connection.uploaded = true;
                        Ok(*connection)
                    }
                    Start::Need(_) => Err(format!(
                        "{host}: the agent was uploaded but cannot be started from {}",
                        cache(user)
                    )),
                }
            }
        }
    }

    pub fn upload_file(&self, hash: &str, path: &std::path::Path) -> Result<(), String> {
        self.store("files", hash, path)
    }

    pub fn upload_code(&self, hash: &str, path: &std::path::Path) -> Result<(), String> {
        self.store("modules", hash, path)
    }

    fn store(&self, kind: &str, hash: &str, path: &std::path::Path) -> Result<(), String> {
        let host = self.transport.name();
        let mut file = std::fs::File::open(path)
            .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
        let script = file_upload_script(kind, hash, self.user.as_deref(), self.transport.becomes());
        let mut child = self
            .transport
            .command(&script)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                format!("{host}: cannot start {}: {error}", self.transport.program())
            })?;
        let errors = child.stderr.take().map(collect);
        let sent = child
            .stdin
            .take()
            .map(|mut input| std::io::copy(&mut file, &mut input));
        let status = child
            .wait()
            .map_err(|error| format!("{host}: cannot wait for the upload: {error}"))?;
        let errors = errors
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        match (status.success(), sent) {
            (true, Some(Err(error))) => {
                Err(format!("{host}: cannot send `{}`: {error}", path.display()))
            }
            (true, _) => Ok(()),
            (false, _) => Err(failure_message(
                &format!(
                    "{host}: cannot store `{}` in {CACHE}/{kind}",
                    path.display()
                ),
                &errors,
            )),
        }
    }

    pub fn call(&mut self, request: &Request) -> Result<Result<Reply, Failure>, String> {
        let id = self.send(request)?;
        self.answer(id)
    }

    pub fn send(&mut self, request: &Request) -> Result<u32, String> {
        self.next = self.next.wrapping_add(1).max(1);
        let id = self.next;
        let body = to_body(request).map_err(|error| error.to_string())?;
        let bytes = encode(&Frame {
            kind: Kind::Request,
            request: id,
            body,
        })
        .map_err(|error| error.to_string())?;
        self.input
            .write_all(&bytes)
            .and_then(|()| self.input.flush())
            .map_err(|error| self.lost(&format!("cannot send to the agent: {error}")))?;
        Ok(id)
    }

    pub fn answer(&mut self, id: u32) -> Result<Result<Reply, Failure>, String> {
        let frame = self.receive()?;
        if frame.request != id {
            return Err(self.lost(&format!(
                "the agent answered request {} instead of {id}",
                frame.request
            )));
        }
        match frame.kind {
            Kind::Reply => Ok(Ok(
                from_body(&frame.body).map_err(|error| self.lost(&error.to_string()))?
            )),
            Kind::Failure => Ok(Err(
                from_body(&frame.body).map_err(|error| self.lost(&error.to_string()))?
            )),
            other => Err(self.lost(&format!("unexpected {other:?} frame from the agent"))),
        }
    }

    pub fn close(mut self) -> Result<(), String> {
        drop(self.input);
        let status = self
            .child
            .wait()
            .map_err(|error| format!("cannot wait for the agent: {error}"))?;
        let errors = self
            .errors
            .take()
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        if status.success() {
            Ok(())
        } else {
            Err(failure_message("the agent ended with an error", &errors))
        }
    }

    fn receive(&mut self) -> Result<Frame, String> {
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            match self.decoder.next_frame() {
                Ok(Some(frame)) => return Ok(frame),
                Ok(None) => {}
                Err(error) => return Err(self.lost(&error.to_string())),
            }
            let read = self
                .output
                .read(&mut buffer)
                .map_err(|error| self.lost(&format!("cannot read from the agent: {error}")))?;
            if read == 0 {
                return Err(self.lost("the agent closed the connection"));
            }
            self.decoder.push(buffer.get(..read).unwrap_or_default());
        }
    }

    fn lost(&mut self, message: &str) -> String {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let errors = self
            .errors
            .take()
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        failure_message(message, &errors)
    }
}

fn failure_message(message: &str, errors: &str) -> String {
    let errors = errors.trim();
    if errors.is_empty() {
        message.to_owned()
    } else {
        format!("{message}\n  {}", errors.replace('\n', "\n  "))
    }
}

fn collect(mut stream: impl Read + Send + 'static) -> JoinHandle<String> {
    std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stream.read_to_end(&mut text);
        String::from_utf8_lossy(&text).into_owned()
    })
}

fn start(
    transport: &Transport,
    agents: &Agents,
    user: Option<&str>,
    build: Build,
) -> Result<Start, String> {
    let host = transport.name().to_owned();
    let mut child = transport
        .command(&start_script(agents, user, transport.becomes(), build))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("{host}: cannot start {}: {error}", transport.program()))?;
    let (Some(input), Some(mut output), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(format!("{host}: cannot connect to the agent's pipes"));
    };
    let errors = collect(stderr);
    let mut first = [0u8; 1];
    let read = output.read(&mut first).unwrap_or(0);
    if read == 0 || first[0] == b'e' {
        let mut text = Vec::from(first.get(..read).unwrap_or_default());
        let _ = output.read_to_end(&mut text);
        drop(input);
        let _ = child.wait();
        let errors = errors.join().unwrap_or_default();
        let text = String::from_utf8_lossy(&text).into_owned();
        let line = text.lines().next().unwrap_or_default().trim();
        if let Some(arch) = line.strip_prefix(NEED) {
            return Ok(Start::Need(arch.to_owned()));
        }
        if let Some(arch) = line.strip_prefix(UNSUPPORTED) {
            return Err(format!(
                "{host}: no {} for `{arch}`; available: {}",
                build.file(),
                agents.architectures(build)
            ));
        }
        if let Some(user) = user {
            return Err(become_failure(&host, user, transport.becomes(), &errors));
        }
        return Err(failure_message(
            &format!("{host}: the agent did not start"),
            &errors,
        ));
    }
    let mut connection = Connection {
        child,
        input,
        output,
        errors: Some(errors),
        decoder: Decoder::new(),
        next: 0,
        hello: Hello {
            protocol: 0,
            version: String::new(),
            build: String::new(),
        },
        uploaded: false,
        arch: String::new(),
        transport: transport.clone(),
        user: user.map(str::to_owned),
    };
    connection.decoder.push(&first);
    let frame = connection
        .receive()
        .map_err(|error| format!("{host}: no greeting from the agent: {error}"))?;
    if frame.kind != Kind::Hello {
        return Err(format!(
            "{host}: {}",
            connection.lost("the agent did not greet first")
        ));
    }
    let hello: Hello = from_body(&frame.body)
        .map_err(|error| format!("{host}: {}", connection.lost(&error.to_string())))?;
    if hello.protocol != PROTOCOL {
        return Err(format!(
            "{host}: {}",
            connection.lost(&format!(
                "the agent speaks protocol {}, this controller {PROTOCOL}",
                hello.protocol
            ))
        ));
    }
    let Some(binary) = agents.built(&hello.build) else {
        return Err(format!(
            "{host}: {}",
            connection.lost(&format!(
                "the cached agent has hash {}, which matches none of this controller's agents; \
                 remove {}/agent-* on the host",
                hello.build,
                cache(user)
            ))
        ));
    };
    connection.arch = binary.arch.clone();
    connection.hello = hello;
    Ok(Start::Ready(Box::new(connection)))
}

fn become_failure(host: &str, user: &str, method: Become, errors: &str) -> String {
    let name = method.name();
    if errors.contains(SU_ONLY_ROOT) {
        return format!(
            "{host}: su can become `{user}` only when the connection's user is root\n  hint: set `connection.become` to sudo or doas, or connect as root"
        );
    }
    let asks = [
        "password is required",
        "must be run from a terminal",
        "Authentication failure",
    ];
    if asks.iter().any(|text| errors.contains(text)) {
        let hint = match method {
            Become::Su => "su works without a password only when the connection's user is root",
            Become::Sudo | Become::Doas => {
                "Ember becomes other users only without a password for now"
            }
        };
        return format!("{host}: {name} asks for a password to become `{user}`\n  hint: {hint}");
    }
    failure_message(
        &format!("{host}: cannot become `{user}` with {name}"),
        errors,
    )
}

fn upload(transport: &Transport, binary: &AgentBinary, user: Option<&str>) -> Result<(), String> {
    let host = transport.name();
    let bytes = std::fs::read(&binary.path)
        .map_err(|error| format!("cannot read `{}`: {error}", binary.path.display()))?;
    if hash(&bytes) != binary.hash {
        return Err(format!(
            "`{}` changed while Ember was running",
            binary.path.display()
        ));
    }
    let mut child = transport
        .command(&upload_script(&binary.hash, user, transport.becomes()))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("{host}: cannot start {}: {error}", transport.program()))?;
    let errors = child.stderr.take().map(collect);
    let sent = child.stdin.take().map(|mut input| input.write_all(&bytes));
    let status = child
        .wait()
        .map_err(|error| format!("{host}: cannot wait for the upload: {error}"))?;
    let errors = errors
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    if status.success() {
        match sent {
            Some(Err(error)) => Err(format!("{host}: cannot send the agent: {error}")),
            _ => Ok(()),
        }
    } else if let Some(user) = user {
        Err(become_failure(host, user, transport.becomes(), &errors))
    } else {
        Err(failure_message(
            &format!("{host}: cannot store the agent in {CACHE}"),
            &errors,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{Agents, Become, Build, CACHE, Connection, Transport, start_script, upload_script};
    use ember_modules::command;
    use ember_protocol::{Data, Request, to_body};
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    fn built_agent() -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        exe.ancestors()
            .map(|dir| dir.join("ember-agent"))
            .find(|path| path.is_file())
            .expect("build the agent first: cargo build -p ember-agent")
    }

    struct Lab {
        agents_dir: tempfile::TempDir,
        cache: tempfile::TempDir,
    }

    impl Lab {
        fn new() -> Self {
            Self::with_agent(&built_agent())
        }

        fn with_agent(agent: &std::path::Path) -> Self {
            let agents_dir = tempfile::tempdir().unwrap();
            std::fs::copy(
                agent,
                agents_dir
                    .path()
                    .join(format!("ember-agent-{}", std::env::consts::ARCH)),
            )
            .unwrap();
            Self {
                agents_dir,
                cache: tempfile::tempdir().unwrap(),
            }
        }

        fn agents(&self) -> Agents {
            Agents::load(self.agents_dir.path()).unwrap()
        }

        fn transport(&self) -> Transport {
            Transport::Local {
                name: "localhost".to_owned(),
                env: vec![(
                    "XDG_CACHE_HOME".to_owned(),
                    self.cache.path().to_string_lossy().into_owned(),
                )],
                switch: Become::Sudo,
            }
        }

        fn cached(&self) -> Vec<PathBuf> {
            let dir = self.cache.path().join("ember");
            let Ok(entries) = std::fs::read_dir(dir) else {
                return Vec::new();
            };
            entries.map(|entry| entry.unwrap().path()).collect()
        }
    }

    fn echo(connection: &mut Connection, text: &str) -> Data {
        let args = command::Args {
            argv: vec!["echo".to_owned(), text.to_owned()],
            ..command::Args::default()
        };
        let reply = connection
            .call(&Request::Module {
                check: false,
                name: command::NAME.to_owned(),
                args: to_body(&args).unwrap(),
                timeout: None,
            })
            .unwrap()
            .unwrap();
        let Data::Map(entries) = reply.data.unpack().unwrap() else {
            panic!("not a map")
        };
        entries
            .into_iter()
            .find(|(key, _)| key == "stdout")
            .unwrap()
            .1
    }

    #[test]
    fn scripts_stay_on_one_line_without_characters_that_login_shells_treat_specially() {
        let agents = Lab::new().agents();
        for script in [
            start_script(&agents, None, Become::Sudo, Build::Plain),
            start_script(&agents, Some("www-data"), Become::Sudo, Build::Plain),
            start_script(&agents, Some("www-data"), Become::Doas, Build::Plain),
            start_script(&agents, Some("www-data"), Become::Su, Build::Plain),
            upload_script("abc", None, Become::Sudo),
            upload_script("abc", Some("root"), Become::Sudo),
            upload_script("abc", Some("root"), Become::Doas),
            upload_script("abc", Some("root"), Become::Su),
        ] {
            assert!(!script.contains('\n'), "{script}");
            assert!(!script.contains('!'), "{script}");
            assert!(!script.contains('\\'), "{script}");
            assert_eq!(script.matches('\'').count(), 2, "{script}");
        }
    }

    #[test]
    fn the_first_connection_uploads_and_later_ones_reuse_the_cache() {
        let lab = Lab::new();
        let mut first = Connection::open(&lab.transport(), &lab.agents()).unwrap();
        assert!(first.uploaded);
        assert_eq!(echo(&mut first, "one"), Data::Str("one".to_owned()));
        first.close().unwrap();
        let cached = lab.cached();
        assert_eq!(cached.len(), 1, "{cached:?}");
        let mode = std::fs::metadata(&cached[0]).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        let dir_mode = std::fs::metadata(lab.cache.path().join("ember"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(dir_mode & 0o777, 0o700);

        let mut second = Connection::open(&lab.transport(), &lab.agents()).unwrap();
        assert!(!second.uploaded);
        assert_eq!(echo(&mut second, "two"), Data::Str("two".to_owned()));
        second.close().unwrap();
    }

    #[test]
    fn a_foreign_binary_in_the_cache_is_refused() {
        let lab = Lab::new();
        let agents = lab.agents();
        Connection::open(&lab.transport(), &agents)
            .unwrap()
            .close()
            .unwrap();
        let cached = lab.cached().pop().unwrap();
        std::fs::write(&cached, "#!/bin/sh\necho hello\n").unwrap();
        let error = Connection::open(&lab.transport(), &agents).unwrap_err();
        assert!(error.contains("localhost: no greeting"), "{error}");
    }

    #[test]
    fn a_host_of_an_unknown_architecture_is_named() {
        let lab = Lab::new();
        let dir = tempfile::tempdir().unwrap();
        let other = if std::env::consts::ARCH == "aarch64" {
            "x86_64"
        } else {
            "aarch64"
        };
        std::fs::copy(
            built_agent(),
            dir.path().join(format!("ember-agent-{other}")),
        )
        .unwrap();
        let agents = Agents::load(dir.path()).unwrap();
        let error = Connection::open(&lab.transport(), &agents).unwrap_err();
        assert!(error.contains("no ember-agent for"), "{error}");
        assert!(error.contains(other), "{error}");
    }

    #[test]
    #[ignore = "needs the lab: lab/lab.sh up"]
    fn ssh_to_the_lab_uploads_once_and_then_uses_the_cache() {
        let config = concat!(env!("CARGO_MANIFEST_DIR"), "/../../lab/.state/ssh_config");
        let transport = Transport::to(super::Destination {
            host: "ember-target".to_owned(),
            options: vec!["-F".to_owned(), config.to_owned()],
            ..super::Destination::default()
        });
        let musl = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../target/x86_64-unknown-linux-musl/debug/ember-agent"
        );
        assert!(
            std::path::Path::new(musl).is_file(),
            "build it first: lab/lab.sh agent"
        );
        let lab = Lab::with_agent(std::path::Path::new(musl));
        let agents = lab.agents();
        let cleanup = Transport::to(super::Destination {
            host: "ember-target".to_owned(),
            options: vec!["-F".to_owned(), config.to_owned()],
            ..super::Destination::default()
        });
        let status = cleanup.command("rm -rf ~/.cache/ember").status().unwrap();
        assert!(status.success());
        let mut first = Connection::open(&transport, &agents).unwrap();
        assert!(first.uploaded);
        assert_eq!(echo(&mut first, "lab"), Data::Str("lab".to_owned()));
        first.close().unwrap();
        let mut second = Connection::open(&transport, &agents).unwrap();
        assert!(!second.uploaded);
        assert_eq!(echo(&mut second, "again"), Data::Str("again".to_owned()));
        second.close().unwrap();
    }

    #[test]
    fn an_unwritable_cache_is_reported() {
        let lab = Lab::new();
        let transport = Transport::Local {
            name: "localhost".to_owned(),
            env: vec![(
                "XDG_CACHE_HOME".to_owned(),
                "/proc/ember-cannot-write".to_owned(),
            )],
            switch: Become::Sudo,
        };
        let error = Connection::open(&transport, &lab.agents()).unwrap_err();
        assert!(
            error.contains(&format!("cannot store the agent in {CACHE}")),
            "{error}"
        );
    }
}
