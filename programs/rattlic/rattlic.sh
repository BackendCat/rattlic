#!/bin/sh
# Runs the program and hides what is typed meanwhile, which the program can't do itself.
# RATTLIC names the program, if it is not beside this script.

program=${RATTLIC:-$(dirname "$0")/rattlic}
if [ -t 0 ]; then
  settings=$(stty -g)
  trap 'stty "$settings"' EXIT
  trap 'exit 130' HUP TERM
  trap 'exit 131' QUIT
  trap 'stty "$settings"; trap - INT; kill -INT $$' INT
  stty -echo
fi
RATTLIC_WRAPPER="$0" "$program" "$@"
