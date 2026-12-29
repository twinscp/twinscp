import configparser
import json
import os
import tempfile
from dataclasses import asdict, dataclass, field
from pathlib import Path
from urllib.parse import unquote
from uuid import uuid4

CONFIG = Path.home() / ".config" / "twinscp"
MAX_CHANNELS = 32
PROXY_TYPES = ("HTTP", "SOCKS4", "SOCKS5")
DEFAULT_PORTS = {"SFTP": 22, "SCP": 22, "FTP": 21, "FTPS": 21}
TLS_MODES = {"explicit": "Явный TLS (AUTH TLS)", "implicit": "Неявный TLS"}


def default_port(protocol, tls_mode):
    return 990 if protocol == "FTPS" and tls_mode == "implicit" else DEFAULT_PORTS[protocol]


@dataclass
class Session:
    name: str = ""
    folder: str = ""
    host: str = ""
    port: int | None = None
    user: str = ""
    key: str = ""
    local: str = ""
    remote: str = ""
    protocol: str = "SFTP"
    tls_mode: str = "explicit"
    ca_file: str = ""
    id: str = field(default_factory=lambda: uuid4().hex)
    password: str = field(default="", repr=False)
    passphrase: str = field(default="", repr=False)
    auth: str = ""
    remember: bool = False
    use_config: bool = True
    keepalive: int = 30
    max_channels: int = 5
    timeout: int = 0
    strict: bool = False
    remember_host: bool = False
    proxy: str = "direct"  # Empty inherits the application proxy.
    proxy_host: str = ""
    proxy_port: int = 1080
    proxy_user: str = ""
    proxy_password: str = field(default="", repr=False)
    last_local: str = ""
    last_remote: str = ""
    remember_folders: bool = True

    @property
    def connection_key(self):
        return (self.id, self.protocol, self.host, self.port, self.user,
                self.tls_mode if self.protocol == "FTPS" else None)

    def __post_init__(self):
        if self.protocol not in DEFAULT_PORTS:
            raise ValueError(f"Неизвестный протокол: {self.protocol}")
        if self.tls_mode not in TLS_MODES:
            raise ValueError(f"Неизвестный режим TLS: {self.tls_mode}")
        if self.port is None:
            self.port = default_port(self.protocol, self.tls_mode)
        if type(self.max_channels) is not int or not 1 <= self.max_channels <= MAX_CHANNELS:
            raise ValueError(f"Лимит соединений должен быть от 1 до {MAX_CHANNELS}.")
        if type(self.timeout) is not int or not 0 <= self.timeout <= 600:
            raise ValueError("Тайм-аут должен быть от 0 до 600 секунд.")
        if self.proxy not in ("", "direct", *PROXY_TYPES):
            raise ValueError("Неизвестный тип прокси.")
        if not self.auth:
            self.auth = "key" if self.key else "password"


def translate(path, source, target):
    if not source or not path:
        return path
    prefix = source.replace("\\", "/").rstrip("/")
    clean = path.replace("\\", "/")
    if (clean + "/").casefold().startswith(prefix.casefold() + "/"):
        suffix = clean[len(prefix):].lstrip("/")
        return os.path.normpath(os.path.join(target, suffix))
    return path


def read_ini(path, source="", target="", *, skipped_ftps=None):
    data = Path(path).read_bytes()
    try:
        text = data.decode("utf-16" if data.startswith((b"\xff\xfe", b"\xfe\xff")) else "utf-8-sig")
    except UnicodeDecodeError:
        text = data.decode("cp1251")
    ini = configparser.ConfigParser(interpolation=None, strict=False, delimiters=("=",),
                                    allow_no_value=True)
    ini.read_string(text)
    result = []
    for section in ini.sections():
        if not section.lower().startswith("sessions\\"):
            continue
        name = unquote(section[9:]).lstrip("\ufeff").replace("\\", "/").strip("/")
        if not name or name.casefold() == "default settings":
            continue
        values = ini[section]

        def get(key):
            return unquote(values.get(key) or "").lstrip("\ufeff").strip('"')

        if not get("HostName"):
            continue
        port = get("PortNumber")
        protocol = {"0": "SCP", "5": "FTP"}.get(get("FSProtocol"), "SFTP")
        tls_mode = "explicit"
        if protocol == "FTP" and get("Ftps") not in ("", "0"):
            ftps = get("Ftps")
            if ftps not in ("1", "2", "3"):
                if skipped_ftps is not None:
                    skipped_ftps.append(name)
                continue
            protocol = "FTPS"
            tls_mode = "implicit" if ftps == "1" else "explicit"
        folder, _, name = name.rpartition("/")
        result.append(Session(name=name, folder=folder, host=get("HostName"), protocol=protocol,
                              tls_mode=tls_mode,
                              port=int(port) if port.isdecimal() and 0 < int(port) <= 65535 else None,
                              user=get("UserName"), remote=get("RemoteDirectory"),
                              local=translate(get("LocalDirectory"), source, target),
                              key=translate(get("PublicKeyFile"), source, target) if protocol in ("SFTP", "SCP") else ""))
    return result


class Store:
    def __init__(self, path=CONFIG / "sessions.json"):
        self.path = Path(path)
        data = json.loads(self.path.read_text("utf-8")) if self.path.exists() else {}
        # Older profiles without a proxy field inherited the application settings.
        self.sessions = {row["id"]: Session(**{"proxy": "", **row}) for row in data.get("sessions", [])}
        self.folders = set(data.get("folders", []))
        self.parents()

    def _folder_profile(self, session):
        saved = self.sessions.get(session.id)
        if not saved or not saved.remember_folders or not session.remember_folders:
            return None
        return saved if saved.connection_key == session.connection_key else None

    def last_folders(self, session):
        saved = self._folder_profile(session)
        if not saved:
            return "", ""
        # A newly chosen starting folder overrides history only on that side.
        return (saved.last_local if saved.local == session.local else "",
                saved.last_remote if saved.remote == session.remote else "")

    def remember_folders(self, session, local, remote):
        saved = self._folder_profile(session)
        if not saved:
            return False
        before = saved.last_local, saved.last_remote
        if local and saved.local == session.local:
            saved.last_local = local
        if remote and saved.remote == session.remote:
            saved.last_remote = remote
        return before != (saved.last_local, saved.last_remote)

    def parents(self):
        for folder in self.folders.union(s.folder for s in self.sessions.values()):
            while folder:
                self.folders.add(folder)
                folder = folder.rpartition("/")[0]

    def save(self):
        self.parents()
        rows = []
        for session in self.sessions.values():
            row = asdict(session)
            del row["password"], row["passphrase"], row["proxy_password"]
            rows.append(row)
        self.path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        out = tempfile.NamedTemporaryFile("w", dir=self.path.parent, encoding="utf-8",
                                          delete=False)
        temp = Path(out.name)
        try:
            with out:
                json.dump(dict(folders=sorted(self.folders), sessions=rows), out,
                          ensure_ascii=False, indent=2)
            temp.replace(self.path)
        finally:
            temp.unlink(missing_ok=True)

    def unique(self, session):
        names = {s.name for s in self.sessions.values() if s.folder == session.folder}
        base = session.name
        i = 2
        while session.name in names:
            session.name = f"{base} ({i})"
            i += 1
        self.sessions[session.id] = session

    def change_folder(self, old, new=None):
        def inside(path):
            return path == old or path.startswith(old + "/")

        for folder in list(self.folders):
            if inside(folder):
                self.folders.remove(folder)
                if new:
                    self.folders.add(new + folder[len(old):])
        for session in list(self.sessions.values()):
            if inside(session.folder):
                if new:
                    session.folder = new + session.folder[len(old):]
                else:
                    del self.sessions[session.id]

