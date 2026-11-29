#!/usr/bin/env bash
# A hardware regression run for every connected board, with a dated report:
#
#   tests/hardware/run.sh                  # the boards as they are
#   tests/hardware/run.sh --flash          # reflash each first, with its own build options
#   tests/hardware/run.sh --slow --destructive   # more typing; a watchdog reset
#
# Any run.py option passes through (--port, --only, ...). Reports go to
# tests/hardware/reports/<date>_<time>/ (report.md, report.json, log.txt;
# `latest` points at the newest), or $HWTEST_REPORTS. Exit code: 0 all
# passed, 1 something failed, 2 no board answered. For a regular run, e.g.
# from cron: 0 2 * * * cd /path/to/micropython-rs && tests/hardware/run.sh --flash
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
python3 -c "import serial" 2>/dev/null || { echo "run.sh: needs pyserial (pip install pyserial)"; exit 2; }
reports=${HWTEST_REPORTS:-$here/reports}
dir="$reports/$(date +%Y-%m-%d_%H%M%S)"
mkdir -p "$dir"
python3 "$here/run.py" --report "$dir" "$@"
status=$?
ln -sfn "$dir" "$reports/latest"
echo "run.sh: $dir/report.md (exit $status)"
exit $status
