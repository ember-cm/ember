FROM debian:12-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends openssh-server sudo iproute2 \
    && rm -rf /var/lib/apt/lists/* /etc/ssh/ssh_host_* \
    && mkdir -p /run/sshd
COPY entrypoint.sh /entrypoint.sh
COPY fake-docker /usr/local/bin/docker
ENTRYPOINT ["/entrypoint.sh"]
