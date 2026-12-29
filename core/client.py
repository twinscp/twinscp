import stat

from core.ftp_client import FTPClient
from core.sftp_client import SFTPClient
from core.scp_client import SCPClient


def create_client(session, settings=None):
    if settings is not None:
        session = settings.resolve_proxy(session)
    if session.protocol in ("FTP", "FTPS"):
        return FTPClient(session)
    if session.protocol == "SCP":
        return SCPClient(session)
    if session.protocol == "SFTP":
        return SFTPClient(session)
    raise ValueError(f"Неизвестный протокол: {session.protocol}")


def permissions(channel, path, new_mode=None):
    """Read or change permissions only for a regular file or a directory."""
    attrs = channel.lstat(path)
    mode = attrs.st_mode or 0
    if not (stat.S_ISDIR(mode) or stat.S_ISREG(mode)):
        raise ValueError("Изменение прав доступно только для обычных файлов и каталогов.")
    if new_mode is not None:
        if not 0 <= new_mode <= 0o7777:
            raise ValueError("Недопустимый режим доступа.")
        channel.chmod(path, new_mode)
        return new_mode
    if not getattr(attrs, "permissions_known", True):
        return channel.list_permissions(path)
    return stat.S_IMODE(mode)
