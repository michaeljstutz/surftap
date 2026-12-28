#!/usr/bin/env bash
# Paseo calls this with the service name and reads one port from stdout.
set -euo pipefail
bindport reserve "$1" >/dev/null
exec bindport port "$1"
