#!/usr/bin/env bash
# Install Ubuntu packages on a GitHub runner, with a time limit and a second try.
# apt-get has no limit of its own for a mirror that answers and then stops sending:
# such a run held its job for up to 87 minutes. A second try gets a new connection.
#
# Usage: scripts/ci-apt-install.sh PACKAGE...
set -euo pipefail

if [ "$#" -eq 0 ]; then
    echo 'usage: scripts/ci-apt-install.sh PACKAGE...' >&2
    exit 64
fi

# Each normally takes well under a minute.
update_limit=${CI_APT_UPDATE_LIMIT:-120}
install_limit=${CI_APT_INSTALL_LIMIT:-300}

try_install() {
    # `timeout` runs as root too: a user's signal can't end root's apt-get.
    sudo timeout --kill-after=15 "$update_limit" apt-get update &&
        sudo timeout --kill-after=15 "$install_limit" \
            apt-get install -y -o Acquire::Retries=5 "$@"
}

if try_install "$@"; then
    exit 0
fi
echo '::warning::apt-get failed or took too long; trying once more'
# An install that was cut off can leave packages unpacked but not set up, and apt-get
# refuses to work until that is finished.
sudo timeout --kill-after=15 "$install_limit" dpkg --configure -a
try_install "$@"
