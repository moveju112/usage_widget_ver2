use super::*;
use std::{io::Seek, process::Stdio};

pub(super) fn openssh(tool: &str) -> io::Result<Command> {
    #[cfg(unix)]
    return Ok(Command::new(tool));
    #[cfg(windows)]
    Ok(Command::new(
        crate::windows::system_directory()?.join(format!("OpenSSH/{tool}.exe")),
    ))
}

const REGISTER_COMMAND: &str = "ai-usage-tray hub-register || .local/share/gnome-shell/extensions/ai-usage-tray@local/ai-usage-tray hub-register";

// What ssh reports when it ends with 255, and what to do about it. "{}" is the address.
// A changed host key also reports a failed verification, so it comes first.
const SSH_ERRORS: [(&[&str], &str); 7] = [
    (
        &["REMOTE HOST IDENTIFICATION HAS CHANGED"],
        "허브의 호스트 키가 전에 확인한 것과 달라. 허브를 다시 설치한 게 아니면 연결하지 마. 다시 설치했다면 known_hosts에서 이전 키를 지우고 새 지문을 확인해.",
    ),
    (
        &["Host key verification failed", "host key is known for"],
        "허브의 호스트 키를 아직 확인하지 않았어. 터미널에서 ssh {} 로 한 번 접속해 지문을 확인하고 다시 연결해.",
    ),
    (
        &["Permission denied (", "Too many authentication failures"],
        "허브가 이 기기의 SSH 로그인 키를 받아들이지 않았어. 터미널에서 ssh {} 로 비밀번호 없이 로그인되는지 확인해. 암호를 설정한 키는 SSH 에이전트에 먼저 등록해.",
    ),
    (
        &["Could not resolve hostname"],
        "{} 주소를 찾을 수 없어. 주소나 SSH 설정의 호스트 이름을 확인해.",
    ),
    (
        &["Connection refused"],
        "허브가 SSH 접속을 거부했어. SSH 서버가 켜져 있는지 확인해. 포트가 22가 아니면 ~/.ssh/config에 호스트와 포트를 등록해.",
    ),
    (
        &["timed out", "No route to host", "Network is unreachable"],
        "허브에 연결되지 않아. 허브가 켜져 있는지, 주소와 네트워크를 확인해.",
    ),
    (
        &[
            "Bad configuration option",
            "Bad owner or permissions",
            "terminating, ",
        ],
        "SSH 설정 파일에 오류가 있어. ~/.ssh/config의 내용과 파일 권한을 확인해.",
    ),
];

fn registration_error(host: &str, reply: &Value, code: Option<i32>, errors: &str) -> String {
    let line = |text: &str| -> String {
        let text = text.trim().chars().filter(|c| !c.is_control());
        text.take(200).collect()
    };
    if let Some(error) = reply["error"].as_str() {
        return format!("허브에서 이 기기를 등록하지 못했어. {}", line(error));
    }
    let message = match (reply["status"].as_str(), code) {
        (Some("timeout"), _) => {
            return "허브가 제시간에 응답하지 않았어. 허브가 켜져 있는지, 주소와 네트워크를 확인해."
                .into();
        }
        (Some("error"), None) => {
            return "SSH를 실행할 수 없어. OpenSSH 클라이언트가 설치돼 있는지 확인해.".into();
        }
        (_, Some(255)) => {
            if let Some((_, message)) = SSH_ERRORS
                .iter()
                .find(|(signs, _)| signs.iter().any(|sign| errors.contains(sign)))
            {
                return message.replace("{}", host);
            }
            "SSH로 허브에 접속할 수 없어."
        }
        _ => {
            "허브에 접속했지만 ai-usage-tray로 등록하지 못했어. 허브에 최신 버전을 설치했는지 확인해."
        }
    };
    let detail = errors.lines().map(line).rfind(|text| !text.is_empty());
    [Some(message.to_owned()), detail]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n")
}

fn ssh_config(host: &str, runner: bool, dir: &Path, cancel: &AtomicBool) -> io::Result<Value> {
    if !relay::valid_host(host) {
        return Err(io::Error::other(
            "SSH 계정과 주소를 입력해. 예: tray@hub.example.com",
        ));
    }
    let keys = dir.join("hub-keys");
    fs::create_dir_all(&keys)?;
    let dest = keys.join(hash(host));
    let key = dest.join("id_ed25519");
    if !dest.exists() {
        let stage = tempfile::tempdir_in(&keys)?;
        let generated = stage.path().join("id_ed25519");
        let mut command = openssh("ssh-keygen")?;
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let status = command
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(generated)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        if !status.success() {
            return Err(io::Error::other("허브 연결용 SSH 키를 만들 수 없어."));
        }
        fs::rename(stage.path(), &dest)?;
    }
    let (host, key, public) = relay::ssh_settings(&[host.into(), key.into()], "SSH 키가 필요해.")?;
    let mut ssh = openssh("ssh")?;
    ssh.args([
        "-T",
        "-oBatchMode=yes",
        "-oStrictHostKeyChecking=yes",
        "-oClearAllForwardings=yes",
        "-oForwardAgent=no",
        "-oConnectTimeout=5",
        "--",
        &host,
        // A non-interactive SSH login skips profile files that add per-user PATH entries.
        REGISTER_COMMAND,
    ]);
    let device = hash(&public);
    let mut errors = tempfile::tempfile()?;
    let (reply, code) = cli::run_reporting(
        ssh,
        errors.try_clone()?.into(),
        cancel,
        DEADLINE,
        "허브",
        send_json(json!({"version":1,"publicKey":public,"runner":runner})),
    );
    if reply["device"] != device {
        let mut text = Vec::new();
        errors.rewind()?;
        errors.take(MAX_PACKET).read_to_end(&mut text)?;
        return Err(io::Error::other(registration_error(
            &host,
            &reply,
            code,
            &String::from_utf8_lossy(&text),
        )));
    }
    Ok(json!({"version":1,"transport":"ssh","host":host,"key":key,"device":device}))
}

pub fn setup(request: &Value, cancel: &AtomicBool) -> io::Result<Value> {
    let address = request["address"].as_str().ok_or_else(invalid)?.trim();
    let folder = schedule::config_dir();
    fs::create_dir_all(&folder)?;
    let _lock = relay::locked(&folder.join("hub-setup.lock"))?;
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(io::Error::other("허브 연결이 취소됐어."));
    }
    let config = match request["transport"].as_str() {
        Some("ssh") => ssh_config(address, request["runner"] == true, &folder, cancel)?,
        Some("https") => https::configure(
            address,
            request["code"].as_str().ok_or_else(invalid)?.trim(),
            &folder,
            cancel,
        )?,
        _ => return Err(invalid()),
    };
    let endpoint = Endpoint::from_config(&config).ok_or_else(invalid)?;
    let hello = json!({"version":1,"providers":{}});
    if endpoint.request(hello, cancel).is_none() {
        return Err(io::Error::other(match endpoint.transport {
            Transport::Ssh { .. } => {
                "허브에 등록했지만 등록한 키로 접속할 수 없어. 허브의 SSH 서버가 다른 AuthorizedKeysFile을 쓰는지 확인해."
            }
            _ => "등록한 기기로 허브에 연결할 수 없어. 허브 설정을 확인해.",
        }));
    }
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(io::Error::other("허브 연결이 취소됐어."));
    }
    write(&config_file(), &config)?;
    Ok(json!({"version":1,"device":endpoint.device}))
}

// The device shows why the hub refused it, which the shell's own output would bury.
pub fn register() -> io::Result<()> {
    add_device().inspect_err(|err| {
        let _ = crate::publish(&json!({"version":1,"error":err.to_string()}));
    })
}

fn add_device() -> io::Result<()> {
    let input = read_line(io::stdin().lock())?;
    let (device, line) = key_entry(&input)?;
    let dir = state_folder();
    fs::create_dir_all(&dir)?;
    let _lock = relay::locked(&dir.join("lock"))?;
    if input["runner"] == true && runner_taken(&dir, &device)? {
        return Err(io::Error::other(
            "이미 다른 허브 예약 실행 기기가 지정돼 있어.",
        ));
    }
    let ssh = home().join(".ssh");
    let mut directory = fs::DirBuilder::new();
    directory.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        directory.mode(0o700);
    }
    let authorized = ssh.join("authorized_keys");
    #[cfg(windows)]
    let authorized = if unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() } != 0 {
        let path = env_path("ProgramData")
            .ok_or_else(invalid)?
            .join("ssh/administrators_authorized_keys");
        if !path.is_file() {
            return Err(io::Error::other("관리자용 authorized_keys를 먼저 설정해."));
        }
        path
    } else {
        authorized
    };
    directory.create(authorized.parent().ok_or_else(invalid)?)?;
    if authorized.is_symlink() {
        return Err(invalid());
    }
    let mut options = fs::OpenOptions::new();
    options.read(true).append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(&authorized)?;
    file.lock()?;
    let mut current = Vec::new();
    (&file).take(1024 * 1024 + 1).read_to_end(&mut current)?;
    if current.len() > 1024 * 1024 {
        return Err(invalid());
    }
    if !current
        .split(|b| *b == b'\n')
        .any(|row| row.strip_suffix(b"\r").unwrap_or(row) == line.as_bytes())
    {
        let prefix = if current.is_empty() || current.ends_with(b"\n") {
            ""
        } else {
            "\n"
        };
        file.write_all(format!("{prefix}{line}\n").as_bytes())?;
        file.sync_all()?;
    }
    // The first device keeps scheduled calls running until the user moves the role.
    if input["runner"] == true || designated_runner(&dir)?.is_none() {
        claim_runner(&dir, &device)?;
    }
    crate::publish(&json!({"version":1,"device":device}))
}
