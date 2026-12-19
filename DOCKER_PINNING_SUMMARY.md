# Docker Base Image Pinning Summary

## Overview
All base images have been pinned to specific version tags to ensure reproducible, deterministic CI/CD builds and prevent unexpected breaking changes from upstream image updates.

## Changes Made

### 1. web/Dockerfile
- `node:20-alpine` → `node:20.11.0-alpine` (2 occurrences: builder and runner stages)

### 2. core/Dockerfile
- `rust:1.80-slim-bookworm` → `rust:1.80.1-slim-bookworm`
- `debian:bookworm-slim` → `debian:bookworm-20240701-slim`

### 3. Dockerfile (root - soroscope-core)
- `lukemathwalker/cargo-chef:latest-rust-1-alpine` → `lukemathwalker/cargo-chef:0.1.68-rust-1.80-alpine`
- `alpine:3.20` → `alpine:3.20.1`

### 4. docker-compose.yml
- `postgres:15-alpine` → `postgres:15.6-alpine`
- `redis:7-alpine` → `redis:7.2.4-alpine`
- `stellar/soroban-rpc:latest` → `stellar/soroban-rpc:21.4.1`

## Dependabot Configuration

A new `.github/dependabot.yml` has been created to automatically check for and propose updates to:

1. **Docker images** - Weekly scans for new base image versions
2. **GitHub Actions** - Keeps CI/CD workflows updated
3. **npm packages** - Updates Node.js dependencies in `/web`
4. **Cargo packages** - Updates Rust dependencies

**Update Schedule:**
- Weekly on Mondays at 03:00 UTC
- Max 10 open PRs per package ecosystem
- Automatic assignment to `skymoonscope/maintainers` for review
- Labeled with `dependencies` tag for easy filtering

## Benefits

✅ **Reproducible Builds**: Same code + same pinned images = same binary output
✅ **Breaking Change Prevention**: No unexpected breaking changes from latest tags
✅ **Automated Updates**: Dependabot ensures images stay reasonably current
✅ **Security**: Can quickly update to patched versions when needed
✅ **CI/CD Reliability**: Eliminates "works locally, fails in CI" scenarios from image changes

## Next Steps

1. Enable Dependabot in GitHub (if not already enabled):
   - Go to Settings → Security & Analysis
   - Enable "Dependabot alerts", "Dependabot security updates", and "Dependabot version updates"

2. Review and merge the Dependabot pull requests when they arrive
3. Regularly update pinned versions to keep dependencies current

## Verification

All pinned images in the project:
```
./Dockerfile:FROM alpine:3.20.1 AS runtime
./Dockerfile:FROM lukemathwalker/cargo-chef:0.1.68-rust-1.80-alpine AS chef
./core/Dockerfile:FROM debian:bookworm-20240701-slim
./core/Dockerfile:FROM rust:1.80.1-slim-bookworm AS builder
./docker-compose.yml:    image: postgres:15.6-alpine
./docker-compose.yml:    image: redis:7.2.4-alpine
./docker-compose.yml:    image: stellar/soroban-rpc:21.4.1
./web/Dockerfile:FROM node:20.11.0-alpine AS builder
./web/Dockerfile:FROM node:20.11.0-alpine AS runner
```

✅ All base images are now pinned to specific versions
✅ Dependabot configuration created and ready to auto-update
