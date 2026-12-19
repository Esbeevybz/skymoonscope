# Environment Variable Completeness Check

## Overview

`check-env-completeness.sh` is a CI validation script that ensures all environment variables read by the Sky Moon Scope Core application are properly documented in `.env.example` with sample values and descriptive comments.

This prevents silent misconfiguration where developers copy `.env.example` but miss critical variables like `CIRCUIT_BREAKER_THRESHOLD` or `LEDGER_CACHE_TTL_SECS`, causing the app to run with unintended defaults.

## How It Works

### Check 1: Documentation Completeness
Scans the codebase for all environment variables that are read:
- **From `config.rs`**: All fields in the `AppConfig` struct (37 variables)
- **Direct reads**: Any `env::var()` or `std::env::var()` calls across the codebase (11 variables)

Then verifies each variable is documented in `.env.example`.

### Check 2: Comment Verification
Ensures every documented environment variable in `.env.example` has a descriptive comment explaining its purpose.

## Running Locally

```bash
# From the workspace root or core directory
./core/scripts/check-env-completeness.sh

# Example output on success:
# ✓ Check 1: All environment variables are documented
# ✓ Check 2: All env vars in .env.example have comments
# ✓ All checks passed!
```

## CI Integration

The script runs automatically in GitHub Actions as the `config_validation` job:
- Runs on every PR and push to `main`
- Executes before compilation (fast feedback)
- Fails the build if any variables are missing or undocumented

```yaml
# From .github/workflows/ci.yml
config_validation:
  name: Config Validation
  runs-on: ubuntu-latest
  steps:
    - uses: actions/checkout@v4
    - name: Validate environment variable documentation
      run: core/scripts/check-env-completeness.sh
```

## Adding New Environment Variables

When you add a new environment variable to the code:

1. **The script will detect it** at the next CI run
2. **CI will fail** with a clear error message listing the missing variable
3. **Add to `.env.example`**:
   ```env
   # --- Your Section ---
   # One-line explanation of what this variable does
   YOUR_NEW_VAR=sample_value
   ```
4. **Re-run locally**: `./core/scripts/check-env-completeness.sh`
5. **Commit together**: Changes to code and `.env.example` go in the same commit

## Understanding the Output

### Success (exit code 0)
```
✓ All environment variables are documented
✓ All env vars in .env.example have comments
✓ All checks passed!

Summary:
  Config vars (AppConfig struct): 37
  Direct env reads: 15
  Total unique vars: 48
  Documented in .env.example: 54
```

### Failure (exit code 1)
```
✗ The following env vars are read but missing from .env.example:
  - MY_NEW_VAR
  - ANOTHER_MISSING_VAR
```

## False Positive Filtering

The script automatically filters out false positives from the grep patterns:
- URLs (`https://...`, `postgres://...`, `sqlite://...`)
- Paths (`/var/lib/...`, `/bin/...`)
- Default values and example text
- Quoted strings that aren't actually env var names

This ensures the check stays accurate as the codebase evolves.

## Files Involved

- **`.env.example`**: Master list of all environment variables with samples and comments
- **`check-env-completeness.sh`**: The validation script (this directory)
- **`.github/workflows/ci.yml`**: GitHub Actions workflow that runs the check

## Maintenance

The script is designed to be maintainable:
- Clear inline comments explaining each section
- Modular checks (documentation check, comment check)
- Explicit blocklist for false positives (easy to extend)
- Color-coded output for readability

If you need to modify it, start with the section marked with `---` comments explaining what it does.

## Troubleshooting

### Script fails locally but passes on CI
- Ensure you're running from the workspace root or the script's directory
- Check that all env vars you added have uppercase names
- Verify `.env.example` entries don't have leading spaces

### False positives (script flags valid values as missing)
- Check the `BLOCKLIST` regex in the script
- Add your pattern to filter it out
- Test locally: `./core/scripts/check-env-completeness.sh`

### Script doesn't detect my new env var
- Ensure it's read with `std::env::var()` or `env::var()`
- Check the variable name matches what you expect
- Run with `set -x` to debug grep patterns

## Related

- **Issue**: #39 (Environment Variable Completeness)
- **Configuration**: `/core/src/config.rs` (AppConfig struct definition)
- **Example**: `/core/.env.example` (single source of truth for env vars)
