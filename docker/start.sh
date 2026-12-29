#!/bin/sh
set -eu

case "$1" in
  ftp)
    if [ ! -s /tls/server.pem ] || ! openssl x509 -in /tls/server.pem -checkend 86400 -noout ||
        openssl x509 -in /tls/server.pem -noout -ext basicConstraints | grep -q 'CA:TRUE'; then
      openssl req -x509 -newkey rsa:2048 -nodes -days 365 -subj /CN=localhost \
        -addext "basicConstraints=critical,CA:FALSE" -addext "extendedKeyUsage=serverAuth" \
        -addext "subjectAltName=DNS:localhost,IP:127.0.0.1" \
        -keyout /tls/server.key -out /tls/server.pem
    fi
    exec proftpd -n -c /opt/proftpd.conf
    ;;
  implicit)
    exec proftpd -n -D IMPLICIT -c /opt/proftpd.conf
    ;;
  ssh)
    if [ ! -f /keys/host ]; then
      ssh-keygen -q -t ed25519 -N '' -f /keys/host
    fi
    # Disposable encrypted identity for the local integration tests.
    if [ ! -s /keys/test-user ]; then
      printf 'fixture\nfixture\n' | ssh-keygen -q -t ed25519 -f /keys/test-user
    fi
    ssh-keygen -lf /keys/host.pub
    exec /usr/sbin/sshd -D -e -h /keys/host -o AllowUsers=tester \
      -o AuthorizedKeysFile=/keys/test-user.pub -o MaxSessions=2 \
      -o DisableForwarding=yes -o PasswordAuthentication=yes
    ;;
esac

