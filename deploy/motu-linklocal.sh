#!/bin/sh
set -eu
IF="$1"
ip link set "$IF" up
ip addr replace "@ADDR@" dev "$IF"
