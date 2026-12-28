#!/usr/bin/env bash
# Run the rehearsal or the held-out run as a background service, on Linux with systemd.
#
#   tools/addition/in_background.sh rehearse formats
#   tools/addition/in_background.sh held-out formats
#
# It goes on when the terminal closes, keeps the computer awake, also with the lid
# closed, and may use at most 9 GB of memory and no swap. Logging out or switching off
# stops it. The same command then goes on after the last saved condition.
#
# It runs the copy in results/raw/addition/, not the one in target/, so that a new build
# cannot change the program halfway.
set -euo pipefail
cd "$(dirname "$0")/../.."

step=$1
folder=results/raw/addition
mkdir -p "$folder"
exec systemd-run --user --collect --unit="phineas-$step" \
    --working-directory="$PWD" --setenv=RAYON_NUM_THREADS=1 \
    -p MemoryMax=9G -p MemorySwapMax=0 \
    -p StandardOutput="append:$PWD/$folder/$step.log" \
    -p StandardError="append:$PWD/$folder/$step.log" \
    systemd-inhibit --what=sleep:idle:handle-lid-switch --mode=block \
    --who=phineas --why="A long experiment is running" \
    "$PWD/$folder/addition-held-out-program" "$@"
