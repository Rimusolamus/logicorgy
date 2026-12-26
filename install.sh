#!/bin/sh
# Builds the server, then puts its templates and its menu inventory in its data folder. Run it again to update.
set -eu
cd "$(dirname "$0")"

SERVER="$(pwd)/target/release/logic-mcp-rs"

cargo build --release

# The server knows where its data is: its journal lies at the top of that folder.
JOURNAL="$("$SERVER" --call '{"command": "trace"}' | plutil -extract file raw -o - -)"
DATA="${JOURNAL%/*}"

mkdir -p "$DATA/Templates"
ditto resources/Templates "$DATA/Templates"
cp resources/menus-index.json "$DATA/menus-index.json"

echo
echo "Built:     $SERVER"
echo "Data in:   $DATA"
echo "Next:      target/release/logic-mcp-rs --check"
