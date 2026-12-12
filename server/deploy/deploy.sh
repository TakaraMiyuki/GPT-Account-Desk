#!/usr/bin/env bash
# Deploy a locally built musl binary. Run from the server directory after backing up the database and configuration.
# Usage: HOST=root@team.example.com SSH_KEY=~/.ssh/deploy_key ./deploy/deploy.sh
set -euo pipefail

: "${HOST:?set HOST, e.g. root@team.example.com}"
: "${SSH_KEY:?set SSH_KEY, e.g. ~/.ssh/deploy_key}"
BINARY=${BINARY:-target/x86_64-unknown-linux-musl/release/account-desk-server}
REMOTE=/opt/account-desk-server/account-desk-server
SSH=(ssh -i "$SSH_KEY" -o StrictHostKeyChecking=yes "$HOST")
SCP=(scp -i "$SSH_KEY" -o StrictHostKeyChecking=yes)

test -f "$BINARY"

"${SSH[@]}" "test -x $REMOTE && cp $REMOTE ${REMOTE}.previous || true"
"${SCP[@]}" "$BINARY" "$HOST:$REMOTE.new"
"${SSH[@]}" "install -m 0755 $REMOTE.new $REMOTE && rm -f $REMOTE.new && systemctl restart account-desk-server"
sleep 2
"${SSH[@]}" "curl -fsS http://127.0.0.1:8787/healthz"
echo
echo "deployed. Follow docs/DEPLOY.md for rollback with the matching database and configuration."
