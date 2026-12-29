"""Per-connection tunnels. No global socket changes or direct retries."""
import base64
import http.client
import socket
from time import perf_counter

import socks

PROXIES = {"HTTP": socks.HTTP, "SOCKS4": socks.SOCKS4, "SOCKS5": socks.SOCKS5}


def probe_proxy(settings, host, port):
    """Measure tunnel setup without sending application data to the target."""
    start = perf_counter()
    try:
        with connect_proxy(settings, host, port, timeout=10):
            return round((perf_counter() - start) * 1000)
    except socks.SOCKS5AuthError as exc:
        raise OSError("Прокси отклонил аутентификацию. Проверьте логин и пароль.") from exc
    except socket.gaierror as exc:
        raise OSError("Не удалось определить адрес прокси.") from exc
    except (TimeoutError, ConnectionRefusedError, socks.ProxyConnectionError) as exc:
        raise OSError("Прокси не отвечает. Проверьте хост и порт.") from exc


def connect_proxy(session, host, port, timeout):
    if not session.proxy_host or not 1 <= session.proxy_port <= 65535:
        raise ValueError("Укажите хост и порт прокси.")
    if not host or any(c.isspace() or ord(c) < 32 for c in host):
        raise ValueError("Недопустимый адрес сервера.")
    if session.proxy != "HTTP":
        return socks.create_connection(
            (host, port), timeout=timeout, proxy_type=PROXIES[session.proxy],
            proxy_addr=session.proxy_host, proxy_port=session.proxy_port,
            proxy_username=session.proxy_user or None, proxy_password=session.proxy_password or None)

    name = host.strip("[]").encode("idna").decode("ascii")
    target = f"[{name}]:{port}" if ":" in name else f"{name}:{port}"
    headers = [f"CONNECT {target} HTTP/1.1", f"Host: {target}"]
    if session.proxy_user:
        secret = f"{session.proxy_user}:{session.proxy_password}".encode()
        headers.append("Proxy-Authorization: Basic " + base64.b64encode(secret).decode("ascii"))
    raw = socket.create_connection((session.proxy_host, session.proxy_port), timeout)
    try:
        raw.sendall(("\r\n".join(headers) + "\r\n\r\n").encode("ascii"))
        # A buffered read can consume the first FTP greeting or SSH banner along
        # with the proxy's headers when they arrive in a single packet.
        with raw.makefile("rb", buffering=0) as response:
            status = response.readline(4096).split()
            if len(status) < 2 or not status[0].startswith(b"HTTP/") or not status[1].isdigit():
                raise OSError("Некорректный ответ HTTP-прокси.")
            if status[1] == b"407":
                raise OSError("Прокси требует авторизацию (HTTP 407). Проверьте логин и пароль.")
            if status[1] != b"200":
                raise OSError(f"Прокси отклонил CONNECT (HTTP {status[1].decode()}).")
            http.client.parse_headers(response)
        return raw
    except Exception:
        raw.close()
        raise
