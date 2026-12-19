#!/bin/bash
#
# CI check: Verify that all environment variables read in config.rs
# are documented in .env.example with sample values and comments.
#
# Fails if:
#  1. An env var is read in config.rs but missing from .env.example
#  2. An env var in .env.example has no comment explaining it
#
# Exit codes:
#  0 = All checks passed
#  1 = One or more checks failed

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CORE_DIR="$(dirname "$SCRIPT_DIR")"
REPO_ROOT="$(dirname "$CORE_DIR")"

CONFIG_FILE="$CORE_DIR/src/config.rs"
ENV_EXAMPLE="$CORE_DIR/.env.example"

# Colors for output
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
NC='\033[0m' # No Color

echo "Checking environment variable completeness..."
echo "  Config: $CONFIG_FILE"
echo "  Example: $ENV_EXAMPLE"
echo

# --- Extract env vars from config.rs ---

# All fields declared in AppConfig struct map to env vars (uppercase, same name).
# Extract field names from the struct definition and convert to UPPERCASE.
CONFIG_VARS=$(grep -o 'pub [a-z_]*: ' "$CONFIG_FILE" | sed 's/pub //; s/: //' | tr 'a-z' 'A-Z' | sort -u)

# Additionally, check for direct env::var() calls that bypass the config struct.
# These include sys_alarms.rs and other modules.
DIRECT_ENV_READS=$(
  # Find all env::var and std::env::var calls in src/
  grep -rh "std::env::var\|dotenvy::var\|env::var" "$CORE_DIR/src/" 2>/dev/null | \
  # Extract the env var name (quoted string argument)
  grep -o '"[^"]*"' | \
  tr -d '"' | \
  sort -u
)

# Combine all env vars that are read anywhere in the code
ALL_READ_VARS=$(printf "%s\n%s" "$CONFIG_VARS" "$DIRECT_ENV_READS" | grep -v '^$' | sort -u)

# Filter out false positives: vars that are not really environment variables
# but quoted strings extracted by the grep pattern
BLOCKLIST="redis://127.0.0.1:6379|default=|BEGIN RSA|END RSA|^https:/|^http:/|^postgres://|^sqlite://|example\.com|blockdaemon|soroscope|/var/lib|/bin|^json$"
ALL_READ_VARS=$(echo "$ALL_READ_VARS" | grep -vE "$BLOCKLIST")

# --- Extract env vars from .env.example ---

# Lines that contain an env var assignment: NAME=value or NAME=
# Allow underscores, alphanumerics, and spaces in the name (for legacy vars like "Sky Moon Scope_*")
ENV_EXAMPLE_VARS=$(grep -E '^[A-Za-z_][A-Za-z0-9_ ]*=' "$ENV_EXAMPLE" | cut -d= -f1 | sort -u)

# --- Check 1: All read vars are documented ---

echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
echo "Check 1: All environment variables read in code are in .env.example"
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"

MISSING_VARS=()
while IFS= read -r var; do
  # Skip empty vars and common system vars that shouldn't be in .env.example
  if [[ -z "$var" || "$var" == "HOSTNAME" ]]; then
    continue
  fi
  
  if ! echo "$ENV_EXAMPLE_VARS" | grep -q "^${var}$"; then
    MISSING_VARS+=("$var")
  fi
done <<< "$ALL_READ_VARS"

if [ ${#MISSING_VARS[@]} -eq 0 ]; then
  echo -e "${GREEN}✓ All environment variables are documented${NC}"
else
  echo -e "${RED}✗ The following env vars are read but missing from .env.example:${NC}"
  for var in "${MISSING_VARS[@]}"; do
    echo "  - $var"
  done
  echo
  exit 1
fi

# --- Check 2: All documented vars have comments ---

echo
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
echo "Check 2: All entries in .env.example have descriptive comments"
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"

UNCOMMENTED_VARS=()
while IFS= read -r var; do
  # Find the line with this var assignment
  LINE_NUM=$(grep -n "^${var}=" "$ENV_EXAMPLE" | cut -d: -f1 | head -1)
  
  if [ -z "$LINE_NUM" ]; then
    continue
  fi
  
  # Check if there is a comment line(s) before this var
  # Look back up to 5 lines for a comment starting with #
  START_LINE=$((LINE_NUM > 5 ? LINE_NUM - 5 : 1))
  SECTION=$(sed -n "${START_LINE},$((LINE_NUM - 1))p" "$ENV_EXAMPLE" | grep -c "^#" || true)
  
  if [ "$SECTION" -eq 0 ]; then
    UNCOMMENTED_VARS+=("$var")
  fi
done <<< "$ENV_EXAMPLE_VARS"

if [ ${#UNCOMMENTED_VARS[@]} -eq 0 ]; then
  echo -e "${GREEN}✓ All env vars in .env.example have comments${NC}"
else
  echo -e "${RED}✗ The following env vars in .env.example have no comments:${NC}"
  for var in "${UNCOMMENTED_VARS[@]}"; do
    echo "  - $var"
  done
  echo
  exit 1
fi

# --- Summary ---

echo
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
echo -e "${GREEN}✓ All checks passed!${NC}"
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
echo
echo "Summary:"
echo "  Config vars (AppConfig struct): $(echo "$CONFIG_VARS" | wc -l)"
echo "  Direct env reads: $(echo "$DIRECT_ENV_READS" | grep -v '^$' | wc -l)"
echo "  Total unique vars: $(echo "$ALL_READ_VARS" | grep -v '^$' | wc -l)"
echo "  Documented in .env.example: $(echo "$ENV_EXAMPLE_VARS" | grep -v '^$' | wc -l)"
echo

exit 0
