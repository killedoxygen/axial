#!/bin/bash
# /hd behaves like a plain hard disk as soon as /tmp/disk-fast is gone.
set -eux
here=$(cd "$(dirname "$0")" && pwd)
sudo apt-get -o Acquire::Retries=3 install -y --no-install-recommends nbdkit nbdkit-plugin-dev nbd-client gcc pkg-config
modinfo nbd >/dev/null || sudo apt-get install -y "linux-modules-extra-$(uname -r)" || sudo apt-get install -y "linux-modules-$(uname -r)"
sudo modprobe nbd
gcc -shared -fPIC -O2 "$here/disk.c" -o /tmp/disk.so $(pkg-config nbdkit --cflags)
df -h / /mnt || true
truncate -s 12G "$HOME/disk.img"
touch /tmp/disk-fast
nbdkit -U /tmp/disk.sock /tmp/disk.so file="$HOME/disk.img"
sudo nbd-client -unix /tmp/disk.sock /dev/nbd0
echo 1 | sudo tee /sys/block/nbd0/queue/rotational
echo 1024 | sudo tee /sys/block/nbd0/queue/max_sectors_kb || true
cat /sys/block/nbd0/queue/read_ahead_kb /sys/block/nbd0/queue/max_sectors_kb
sudo mkfs.ext4 -q -E lazy_itable_init=0,lazy_journal_init=0 /dev/nbd0
sudo mkdir -p /hd; sudo mount -o noatime /dev/nbd0 /hd; sudo chown "$(id -un)" /hd
