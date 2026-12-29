"""Loopback-only tunnel fixture for the local FTP and SSH test servers."""
import base64
import select
import socket
import socketserver
from contextlib import contextmanager
from threading import Thread

from core.settings import Settings


class Tunnel(socketserver.StreamRequestHandler):
    timeout = 5

    def request_port(self):
        read = self.rfile.read
        if self.server.kind == "HTTP":
            method, authority, _ = self.rfile.readline(512).split()
            host, port = authority.split(b":")
            assert method == b"CONNECT" and host == b"127.0.0.1"
            headers = []
            while line := self.rfile.readline(512).strip():
                headers.append(line)
            if b"Proxy-Authorization: Basic " + base64.b64encode(b"test:pass") not in headers:
                self.wfile.write(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
                return None
            self.wfile.write(b"HTTP/1.1 200 OK\r\nProxy-Agent: local\r\n\r\n")
            return int(port)
        if self.server.kind == "SOCKS4":
            assert read(2) == b"\x04\x01"
            port = int.from_bytes(read(2), "big")
            assert read(4) == socket.inet_aton("127.0.0.1")
            assert read(5) == b"test\x00"
            self.wfile.write(b"\x00\x5a" + bytes(6))
            return port
        assert read(1) == b"\x05" and 2 in read(read(1)[0])
        self.wfile.write(b"\x05\x02")
        assert read(1) == b"\x01" and read(read(1)[0]) == b"test" and read(read(1)[0]) == b"pass"
        self.wfile.write(b"\x01\x00")
        assert read(4) == b"\x05\x01\x00\x01" and read(4) == socket.inet_aton("127.0.0.1")
        port = int.from_bytes(read(2), "big")
        self.wfile.write(b"\x05\x00\x00\x01" + bytes(6))
        return port

    def handle(self):
        port = self.request_port()
        if not port:
            return
        self.server.ports.append(port)
        with socket.create_connection(("127.0.0.1", port), timeout=5) as target:
            peers = {target: self.request, self.request: target}
            try:
                while ready := select.select(list(peers), [], [], 10)[0]:
                    for source in ready:
                        data = source.recv(65536)
                        if not data:
                            return
                        peers[source].sendall(data)
            except ConnectionError:
                return


@contextmanager
def local_proxy(kind):
    with socketserver.ThreadingTCPServer(("127.0.0.1", 0), Tunnel) as server:
        server.daemon_threads = True
        server.kind = kind
        server.ports = []
        thread = Thread(target=server.serve_forever, args=(.02,), daemon=True)
        thread.start()
        try:
            yield Settings(proxy=kind, proxy_host="127.0.0.1", proxy_port=server.server_address[1],
                           proxy_user="test", proxy_password="" if kind == "SOCKS4" else "pass"), server.ports
        finally:
            server.shutdown()
            thread.join()
