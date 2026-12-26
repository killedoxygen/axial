#!/bin/bash
set -eu
sudo mkdir -p /etc/systemd/resolved.conf.d
printf '[Resolve]\nDNS=1.1.1.1 8.8.8.8\nDomains=~.\n' | sudo tee /etc/systemd/resolved.conf.d/public-dns.conf > /dev/null
sudo systemctl restart systemd-resolved
sudo apt-get -o Acquire::Retries=3 update -qq
sudo apt-get -o Acquire::Retries=3 install -y --no-install-recommends xvfb xauth x11-xserver-utils libgl1-mesa-dri libvulkan1 mesa-vulkan-drivers mesa-utils libegl1 libegl-mesa0 libopenal1 openbox xdotool imagemagick dbus-x11 webkit2gtk-driver > /dev/null
Xvfb :99 -screen 0 1440x900x24 +extension GLX > /dev/null 2>&1 &
sleep 2
export DISPLAY=:99
eval "$(dbus-launch --sh-syntax)"
openbox > /dev/null 2>&1 &
xsetroot -solid '#4a6a8a' || true
{ echo "DISPLAY=:99"; echo "DBUS_SESSION_BUS_ADDRESS=$DBUS_SESSION_BUS_ADDRESS"; echo "LIBGL_ALWAYS_SOFTWARE=1"; echo "GALLIUM_DRIVER=llvmpipe"; echo "ALSOFT_DRIVERS=null"; } >> "$GITHUB_ENV"
glxinfo -B | head -20
dpkg -l | grep -E 'fuse|libwebkit2gtk' || true
