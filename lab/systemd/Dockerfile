FROM debian:12
RUN apt-get update \
    && apt-get install -y --no-install-recommends systemd systemd-sysv dbus openssh-server sudo iproute2 kmod procps cron locales git python3 python3-pip python3-venv ufw opendoas ca-certificates gnupg curl \
    && rm -rf /var/lib/apt/lists/* /etc/ssh/ssh_host_* \
    && rm -f /lib/systemd/system/multi-user.target.wants/getty.target \
    && systemctl mask getty.target console-getty.service systemd-firstboot.service systemd-logind.service \
    && systemctl enable ssh
COPY entrypoint.sh /entrypoint.sh
STOPSIGNAL SIGRTMIN+3
ENTRYPOINT ["/entrypoint.sh"]
