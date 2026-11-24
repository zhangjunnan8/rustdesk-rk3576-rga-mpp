#!/bin/sh
# Xfwm's automatic vblank can stall the K7 X11 root surface without a physical scanout.
case "${DISPLAY:-}" in :0|:0.0) ;; *) exit 0 ;; esac
grep -aq 'KICKPI K7' /proc/device-tree/model || exit 0
outputs=$(xrandr --query) || exit 0
printf '%s\n' "$outputs" | grep -q ' disconnected' || exit 0
if printf '%s\n' "$outputs" | grep -q ' connected'; then exit 0; fi
exec xfwm4 --replace --vblank=off
