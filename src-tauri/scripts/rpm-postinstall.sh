#!/bin/sh
set -e

# RAM-clean helper: run as root without a password prompt.
if [ -f /usr/bin/stacer-plus-clean-ram ]; then
  chown root:root /usr/bin/stacer-plus-clean-ram 2>/dev/null || true
  chmod 4755 /usr/bin/stacer-plus-clean-ram 2>/dev/null || true
fi

for f in /usr/share/polkit-1/actions/com.spark.stacerplus.policy \
         /usr/share/polkit-1/rules.d/90-stacer-plus.rules; do
  if [ -f "$f" ]; then
    chmod 0644 "$f" 2>/dev/null || true
  fi
done

# Remove the rule installed by older versions in a folder polkit does not read.
rm -f /usr/lib/polkit-1/rules.d/90-stacer-plus.rules 2>/dev/null || true

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database -q /usr/share/applications || true
fi

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi

exit 0
