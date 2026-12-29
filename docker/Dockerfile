FROM debian:bookworm-slim
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    openssh-server openssh-client openssl proftpd-core proftpd-mod-crypto netcat-openbsd \
    && rm -rf /var/lib/apt/lists/* /etc/ssh/ssh_host_* \
    && mkdir -p /run/sshd \
    && useradd -m -s /bin/sh tester && echo 'tester:twinscp' | chpasswd
COPY start.sh proftpd.conf /opt/
RUN sed -i 's/\r$//' /opt/start.sh /opt/proftpd.conf
ENTRYPOINT ["sh", "/opt/start.sh"]

