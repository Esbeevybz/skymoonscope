# Contributing to Sky Moon Scope

Thank you for your interest in contributing to *Sky Moon Scope*! We are excited to have you as part of our community.

As a project in the *Stellar Wave Program*, we value collaboration and clear communication. Please use the following guides to help you get started:

## 💈 Guides

- [**Development & Setup**](./docs/development.md): How to set up the monorepo and our coding standards.
- [**How to Open a Pull Request**](./docs/pull-requests.md): Our step-by-step workflow for submitting code.
- [**Reporting Issues**](./docs/issues.md): How to report bugs or suggest new features.

## 📵 Mobile Viewport Checklist

To prevent horizontal scroll overflow on mobile screen widths, follow these steps when making changes to responsive layouts:

1. Add `max-w-full overflow-x-auto` to resource data table containers.
2. Wrap responsive flex grids with proper breakpoint utility classes.
3. Test layout at 375px mobile breakpoint.

### Acceptance Criteria

- Inspect the site using mobile view mode in DevTools.
- Confirm zero horizontal body scrollbar.

## 🧪 Running Integration Tests

Integration tests exercise the full stack against real dependent services (database, cache, etc.) running in Docker. Follow the steps below to run them locally.

### Prerequisites

- **Docker Engine** installed and running (v20.10 or newer).
- **Docker Compose plugin** (`docker compose`, v2 or newer). Verify with:

  ```bash
  docker compose version
  ```

- **Environment variables** configured for the test stack. Copy the example file and fill in any required values:

  ```bash
  cp .env.example .env
  ```

  See `.env.example` for the full list of variables and their descriptions.

### Setup

1. Start the dependent services in the background:

   ```bash
   docker compose up -d
   ```

2. Wait for all services to report a healthy status before running the tests:

   ```bash
   docker compose ps
   ```

   Every service should show `healthy` in the `STATUS` column. If a service is still starting, wait a few seconds and re-run the command.

### Running the Integration Test Suite

Once the services are healthy, run the integration tests:

```bash
cargo test --test integration
```

### Expected Output

A successful run looks similar to the following:

```text
   Compiling sky-moon-scope v0.1.0 (/path/to/sky-moon-scope)
    Finished test [unoptimized + debuginfo] target(s) in 12.34s
     Running tests/integration.rs (target/debug/deps/integration-abc123)

running 8 tests
test test_database_connection ... ok
test test_create_resource ... ok
test test_list_resources ... ok
test test_update_resource ... ok
test test_delete_resource ... ok
test test_authentication_flow ... ok
test test_pagination ... ok
test test_error_handling ... ok

test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.21s
```

All tests should report `ok` and the summary line should show `0 failed`.

### Tear Down

When you are finished, stop and remove the services:

```bash
docker compose down
```

## 💅 Questions?
Feel free to open an **Issue** or reach out to the *SkyMoonLabs* team. Let's build the best Soroban developer tools together!