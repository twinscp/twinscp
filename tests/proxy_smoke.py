"""Run against the project's running Docker Compose test services."""
import base64
import subprocess
from contextlib import closing

import paramiko

from core.client import create_client
from core.session_store import PROXY_TYPES
from core.settings import ConnectionDefaults
from tests.docker_smoke import LOGIN, roundtrip
from tests.proxy_server import local_proxy


def main():
    public = subprocess.check_output(
        ["docker", "compose", "exec", "-T", "ssh", "cat", "/keys/host.pub"]
    ).split()[1]
    key = paramiko.Ed25519Key(data=base64.b64decode(public))
    for protocol, port, tls in [
        ("SFTP", 2222, "explicit"), ("SCP", 2222, "explicit"), ("FTP", 2121, "explicit"),
        ("FTPS", 2121, "explicit"), ("FTPS", 2990, "implicit"),
    ]:
        defaults = ConnectionDefaults(protocol=protocol, port=port, tls_mode=tls,
                                      timeout=12, use_config=False, user=LOGIN["user"])
        session = defaults.session()
        session.proxy = ""
        session.host, session.password = LOGIN["host"], LOGIN["password"]
        session.ca_file = "twinscp-test.pem"
        for kind in PROXY_TYPES:
            with local_proxy(kind) as (prefs, ports), closing(create_client(session, prefs)) as client:
                if protocol in ("SFTP", "SCP"):
                    client.ssh.get_host_keys().add("[127.0.0.1]:2222", key.get_name(), key)
                client.run(roundtrip)
                assert ports[0] == port
                assert len(ports) == 1 if port == 2222 else len(ports) >= 4
                print(protocol, port, kind, "OK", flush=True)


if __name__ == "__main__":
    main()
