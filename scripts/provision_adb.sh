#!/usr/bin/env bash
# One-time phone setup over ADB (USB or wireless debugging). No root needed.
# Usage: scripts/provision_adb.sh [package] [adb serial]
set -euo pipefail

PKG="${1:-com.continuity.app}"
SERIAL="${2:-}"
MAC="02:00:00:00:00:01"
ROLE=android.app.role.COMPANION_DEVICE_APP_STREAMING
ADB=(adb); [ -n "$SERIAL" ] && ADB=(adb -s "$SERIAL")
sh() { "${ADB[@]}" shell "$@"; }

"${ADB[@]}" get-state >/dev/null
echo "Device: $(sh getprop ro.product.model) / Android $(sh getprop ro.build.version.release) (SDK $(sh getprop ro.build.version.sdk))"

# 1. App-streaming role (grants CREATE_VIRTUAL_DEVICE, ADD_TRUSTED_DISPLAY, ...).
#    Android 14-15 only: Android 16+ removed the bypass for this role.
#    The bypass must stay ON: the role controller re-checks holders on package changes and
#    revokes the role from a non-system app if qualification checks are enforced again.
sh cmd role set-bypassing-role-qualification true
sh cmd role add-role-holder --user 0 "$ROLE" "$PKG"

# 2. Companion association with the APP_STREAMING device profile. Android 15 rejects virtual
#    device creation for associations without a profile ("device profile null").
sh cmd companiondevice disassociate 0 "$PKG" "$MAC" >/dev/null 2>&1 || true
sh cmd companiondevice associate 0 "$PKG" "$MAC" "$ROLE"

# 3. Runtime permissions (on Xiaomi these need "USB debugging (Security settings)").
sh pm grant "$PKG" android.permission.RECORD_AUDIO || true
sh pm grant "$PKG" moe.shizuku.manager.permission.API_V23 || true

# 4. Xiaomi HyperOS/MIUI: without these, launches onto the cast display are silently aborted
#    when the phone is locked ("KeyguardLocked") or the app is in the background.
if [ -n "$(sh getprop ro.miui.ui.version.name)" ] || [ -n "$(sh getprop ro.mi.os.version.name)" ]; then
  sh appops set "$PKG" 10020 allow   # Show on lock screen
  sh appops set "$PKG" 10021 allow   # Display pop-up windows while running in the background
fi

echo "Role holders: $(sh cmd role get-role-holders --user 0 "$ROLE")"
sh dumpsys companiondevice | grep -o "mPackageName='$PKG'.*mDeviceProfile='[^']*'" | sed "s/mDeviceMacAddress.*mDeviceProfile/profile/" || true
echo "Done."
