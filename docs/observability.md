# Observability

This document describes the metrics, logs, and example Prometheus alert rules used for
SLO alerting. It covers simulation latency, HTTP error rates, and leader lock
instrumentation.

## Simulation latency

The simulation latency histogram is exported as `simulation_latency_ms` and includes
the standard Prometheus `_count` and `_sum` time series alongside the bucket series:

- `simulation_latency_ms_bucket{le="..."}`
- `simulation_latency_ms_count`
- `simulation_latency_ms_sum`

Because `_count` and `_sum` are exported, average latency can be computed with a
ratio expression suitable for SLO alerting:

```yaml
groups:
  - name: simulation-latency-slo
    rules:
      - alert: SimulationLatencyHigh
        expr: |
          rate(simulation_latency_ms_sum[5m]) / rate(simulation_latency_ms_count[5m]) > 500
        for: 10m
        labels:
          severity: warning
        annotations:
          summary: "Average simulation latency is above SLO threshold"
          description: >-
            The average simulation latency over the last 5 minutes is
            {{ $value | humanize }} ms, which exceeds the 500 ms SLO threshold.
```

Adjust the threshold (`500` ms above) to match your SLO. The `for` duration prevents
alerting on short-lived spikes.

## HTTP error rate

The error middleware increments a counter for every error response:

- `http_errors_total{status_code, path}`

`status_code` is the HTTP status code returned to the client and `path` is the
matched route path. Example alert rule for elevated error rates:

```yaml
groups:
  - name: http-error-rate-slo
    rules:
      - alert: HTTPErrorRateHigh
        expr: |
          sum(rate(http_errors_total[5m])) by (status_code) > 1
        for: 5m
        labels:
          severity: warning
        annotations:
          summary: "Elevated HTTP error rate for status {{ $labels.status_code }}"
          description: >-
            The error rate for status code {{ $labels.status_code }} is
            {{ $value | humanize }} errors/sec over the last 5 minutes.
```

To alert on server errors only, filter by status code:

```yaml
      - alert: HTTPServerErrorRateHigh
        expr: |
          sum(rate(http_errors_total{status_code=~"5.."}[5m])) by (status_code, path) > 0.5
        for: 5m
        labels:
          severity: critical
        annotations:
          summary: "Elevated 5xx error rate on {{ $labels.path }}"
```

## Leader lock

Leader lock acquisition and release are instrumented with:

- Gauge `leader_lock_held{service}` — set to `1` while the service holds the leader
  lock and `0` when it does not. Use this gauge to detect failover gaps and to
  compute leader availability:

```yaml
groups:
  - name: leader-lock
    rules:
      - alert: LeaderLockNotHeld
        expr: |
          min_over_time(leader_lock_held[5m]) == 0
        for: 1m
        labels:
          severity: critical
        annotations:
          summary: "Service {{ $labels.service }} is not holding the leader lock"
```

- Structured log events emitted on acquisition and release, each carrying a
  timestamp so failover gaps can be measured from logs as well as metrics. Look for
  the leader lock transition events (acquire/release) in the service logs when
  investigating failover timing.