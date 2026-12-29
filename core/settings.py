"""Preferences shared by all session tabs."""
import json
import os
import shutil
import tempfile
import time
from dataclasses import asdict, dataclass, field, fields, replace
from pathlib import Path

from core.session_store import DEFAULT_PORTS, MAX_CHANNELS, PROXY_TYPES, TLS_MODES, Session


def _validate_types(obj):
    for f in fields(obj):
        if type(getattr(obj, f.name)) is not f.type:
            raise ValueError(f"Недопустимый тип параметра {f.name} в settings.json.")


@dataclass(frozen=True)
class ConnectionDefaults:
    protocol: str = "SFTP"
    tls_mode: str = "explicit"
    port: int = 0
    user: str = ""
    local: str = ""
    remote: str = ""
    max_channels: int = 5
    timeout: int = 0
    auth: str = "password"
    key: str = ""
    use_config: bool = True
    keepalive: int = 30
    strict: bool = False
    remember_host: bool = False
    remember_folders: bool = True

    def __post_init__(self):
        _validate_types(self)
        if self.protocol not in DEFAULT_PORTS or self.tls_mode not in TLS_MODES:
            raise ValueError("Проверьте протокол и режим TLS.")
        if not 0 <= self.port <= 65535 or not 1 <= self.max_channels <= MAX_CHANNELS:
            raise ValueError("Проверьте порт и лимит соединений.")
        if not 0 <= self.timeout <= 600 or not 0 <= self.keepalive <= 86400:
            raise ValueError("Проверьте тайм-аут и интервал keep-alive.")
        if self.auth not in ("password", "key", "agent"):
            raise ValueError("Неизвестный метод аутентификации SSH.")

    def session(self, folder=""):
        values = asdict(self)
        values["port"] = self.port or None
        if self.protocol in ("FTP", "FTPS"):
            values.update(auth="password", key="")
        return Session(folder=folder, **values)


@dataclass(frozen=True)
class Settings:
    editor: str = ""
    double_click: str = "edit"
    auto_upload: bool = True
    retention_days: int = 0
    defaults: ConnectionDefaults = ConnectionDefaults()
    proxy: str = ""
    proxy_host: str = ""
    proxy_port: int = 1080
    proxy_user: str = ""
    proxy_password: str = field(default="", repr=False)
    proxy_remember: bool = False
    show_hidden: bool = False
    natural_sort: bool = False
    folders_by_name: bool = False
    size_in_bytes: bool = False
    swap_panels: bool = False
    wrap_text: bool = False
    font_size: int = 0
    tab_width: int = 8
    fit_image: bool = True

    def __post_init__(self):
        _validate_types(self)
        if self.double_click not in ("edit", "view"):
            raise ValueError("Проверьте параметры редактора в settings.json.")
        if not 0 <= self.retention_days <= 365:
            raise ValueError("Срок хранения должен быть от 0 до 365 дней.")
        if self.proxy not in ("", *PROXY_TYPES) or not 1 <= self.proxy_port <= 65535:
            raise ValueError("Проверьте тип и порт прокси.")
        if self.proxy and not self.proxy_host.strip():
            raise ValueError("Укажите хост прокси.")
        if not 0 <= self.font_size <= 48 or not 1 <= self.tab_width <= 16:
            raise ValueError("Проверьте размер шрифта и табуляцию.")

    @property
    def proxy_account(self):
        return json.dumps([self.proxy, self.proxy_host, self.proxy_port, self.proxy_user])

    def resolve_proxy(self, session):
        if session.proxy == "direct":
            return replace(session, proxy="", proxy_host="", proxy_user="", proxy_password="")
        if session.proxy or not self.proxy:
            return session
        return replace(session, proxy=self.proxy, proxy_host=self.proxy_host, proxy_port=self.proxy_port,
                       proxy_user=self.proxy_user, proxy_password=self.proxy_password)

    @staticmethod
    def _read(path):
        data = json.loads(path.read_text("utf-8-sig")) if path.exists() else {}
        if not isinstance(data, dict):
            raise ValueError("Ожидался объект JSON в settings.json.")
        return data

    @classmethod
    def load(cls, path):
        data = cls._read(path)
        data.pop("proxy_password", None)
        defaults = data.get("defaults", {})
        if not isinstance(defaults, dict):
            raise ValueError("Ожидался объект defaults в settings.json.")
        data["defaults"] = ConnectionDefaults(**{f.name: defaults[f.name]
                                                 for f in fields(ConnectionDefaults) if f.name in defaults})
        return cls(**{f.name: data[f.name] for f in fields(cls) if f.name in data})

    def save(self, path):
        data = self._read(path)
        data.update(asdict(self))
        del data["proxy_password"]
        path.parent.mkdir(parents=True, mode=0o700, exist_ok=True)
        out = tempfile.NamedTemporaryFile("w", dir=path.parent, encoding="utf-8", delete=False)
        temp = Path(out.name)
        try:
            with out:
                json.dump(data, out, ensure_ascii=False, indent=2)
            temp.replace(path)
        finally:
            temp.unlink(missing_ok=True)


def temp_root():
    base = Path(tempfile.gettempdir()) / "twinscp"
    base.mkdir(mode=0o700, exist_ok=True)
    if base.is_symlink() or (os.name == "posix" and base.stat().st_uid != os.getuid()):
        raise PermissionError(f"Недоступный временный каталог: {base}")
    return base


def close_workspace(root, synced, has_unsent, days):
    """Keep the original paths of both uploaded and unsubmitted edits."""
    # In a mixed workspace only mark the individual synchronised subdirectories.
    for folder in synced if has_unsent else [root]:
        if not days:
            shutil.rmtree(folder, ignore_errors=True)
            if not folder.exists():
                continue
        marker = ".synced-" + folder.name if has_unsent else ".synced"
        (root / marker).touch(exist_ok=False)


def expire_copies(days):
    """Only remove editing directories marked at the end of a session."""
    cutoff = time.time() - days * 86400
    for folder in temp_root().glob("edit-*"):
        marker = folder / ".synced"
        try:
            if folder.is_symlink() or not folder.is_dir() or marker.is_symlink():
                continue
            if marker.is_file():
                if marker.stat().st_mtime <= cutoff:
                    shutil.rmtree(folder)
                continue
            for child in folder.iterdir():
                if child.is_symlink() or not child.is_dir():
                    continue
                mark = folder / (".synced-" + child.name)
                if not mark.is_symlink() and mark.is_file() and mark.stat().st_mtime <= cutoff:
                    shutil.rmtree(child)
                    mark.unlink()
        except OSError:
            # A running editor may still have the file open. Try again later.
            continue

