#!/bin/sh
set -eu

[ -f /hostkeys/ssh_host_ed25519_key ] || ssh-keygen -q -t ed25519 -N '' -f /hostkeys/ssh_host_ed25519_key
install -m 600 /hostkeys/ssh_host_ed25519_key /etc/ssh/ssh_host_ed25519_key
install -m 644 /hostkeys/ssh_host_ed25519_key.pub /etc/ssh/ssh_host_ed25519_key.pub

id ops >/dev/null 2>&1 || useradd -m -s /bin/bash -u 1000 ops
install -d -m 700 -o ops -g ops /home/ops/.ssh
install -m 600 -o ops -g ops /state/lab_key.pub /home/ops/.ssh/authorized_keys
passwd -l ops >/dev/null
echo 'ops ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/ops
chmod 440 /etc/sudoers.d/ops
echo 'permit nopass ops' > /etc/doas.conf

cat > /etc/ssh/sshd_config.d/lab.conf <<CONF
PasswordAuthentication no
KbdInteractiveAuthentication no
PermitRootLogin no
CONF

if [ -n "${LAB_DELAY:-}" ]; then
  tc qdisc replace dev eth0 root netem delay "$LAB_DELAY"
fi

mount -o remount,rw /sys/fs/cgroup
for file in /etc/hosts /etc/hostname; do
  cp "$file" "/run/lab-$(basename "$file")"
  umount "$file"
  cp "/run/lab-$(basename "$file")" "$file"
done
exec /lib/systemd/systemd
