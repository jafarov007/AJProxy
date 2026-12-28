#!/bin/bash
# Runs inside the box as its root: starts the site and the screen, then the
# check as an ordinary user, because Chrome refuses to run as root.
export __EGL_VENDOR_LIBRARY_FILENAMES=/usr/share/glvnd/egl_vendor.d/50_mesa.json __GLX_VENDOR_LIBRARY_NAME=mesa
export LIBGL_ALWAYS_SOFTWARE=1 XDG_RUNTIME_DIR=/tmp/run HOME=/tmp/home LANG=C.UTF-8 LP_NUM_THREADS=2
unset WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS XAUTHORITY
mkdir -p -m 700 $XDG_RUNTIME_DIR /tmp/home /tmp/site
mkdir -m 1777 /tmp/.X11-unix
python3 -I /tmp/in/live/site.py /tmp/site >/tmp/out/site.log 2>&1 &
(until [ -e /tmp/site/site.ready ]; do sleep .05; done; exec node /tmp/in/live/site2.mjs /tmp/site) >/tmp/out/site2.log 2>&1 &
weston --backend=headless --width=1500 --height=960 --socket=w --idle-time=0 >/tmp/out/weston.log 2>&1 &
for _ in $(seq 100); do [ -S $XDG_RUNTIME_DIR/w ] && break; sleep .05; done
WAYLAND_DISPLAY=w Xwayland :99 -noreset -geometry 1440x900 >/tmp/out/x.log 2>&1 &
export DISPLAY=:99
for _ in $(seq 100); do xdotool getdisplaygeometry >/dev/null 2>&1 && [ -e /tmp/site/site2.ready ] && break; sleep .05; done
cd /tmp/in/live
PYTHONDONTWRITEBYTECODE=1 exec unshare --user --map-user=1000 --map-group=1000 dbus-run-session -- python3 checks.py "$1"
