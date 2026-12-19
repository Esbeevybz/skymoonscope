# Build stage
FROM rust:1.80.1-slim-bookworm AS builder
WORKDIR /app
COPY . .
RUN cargo build --release -p soroscope-core

# Final stage
FROM debian:bookworm-20240701-slim
# Install required libraries
RUN apt-get update && apt-get install -y libssl-dev ca-certificates curl && rm -rf /var/lib/apt/lists/*
# Create non-root user/group with UID/GID 1001
RUN groupadd --gid 1001 skymoon && useradd --uid 1001 --gid 1001 --create-home --shell /usr/sbin/nologin skymoon
WORKDIR /app
COPY --from=builder /app/target/release/soroscope-core .
RUN chown -R skymoon:skymoon /app
USER skymoon
EXPOSE 8080
CMD ["./soroscope-core"]