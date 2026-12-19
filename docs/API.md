# API Reference

This document is a human-readable summary of the HTTP API exposed by the server. The authoritative, machine-readable contract is an **OpenAPI 3.1** specification served by the running server at:

```
GET /openapi.json
```

Point any OpenAPI 3.1 compatible tool (Swagger UI, Redoc, Insomnia, Postman, `openapi-generator`, etc.) at that URL to browse the full schema, including every request/response model and validation rule.

> **Note:** The tables below are a convenience summary. If they ever disagree with `/openapi.json`, the spec is correct.

---

## Conventions

- **Base URL:** the address the server is listening on (e.g. `http://localhost:8080`).
- **Content type:** all request bodies and responses are `application/json` unless noted otherwise.
- **Authentication:** endpoints that require a credential expect it in the `Authorization` header (see the individual endpoint notes and the security scheme in `/openapi.json`).
- **Errors:** failures return a JSON object of the shape:

  ```json
  { "error": "human readable message" }
  ```

  with an appropriate HTTP status code (`400` validation error, `401` unauthorized, `404` not found, `409` conflict, `500` internal error).

---

## Health & Metadata

| Method | Path | Purpose | Request | Response |
|--------|------|---------|---------|----------|
| `GET` | `/health` | Liveness/readiness probe | — | `200` `{ "status": "ok" }` |
| `GET` | `/openapi.json` | OpenAPI 3.1 specification | — | `200` OpenAPI document (`application/json`) |

---

## Endpoints

> The route tables below are grouped by resource. Each row lists the HTTP method, path, purpose, the key request parameters or body fields, and the shape of the response.

### General

| Method | Path | Purpose | Key request fields | Response shape |
|--------|------|---------|--------------------|----------------|
| `GET` | `/` | Service banner / basic info | — | `200` `{ "name": string, "version": string }` |

### Resources

| Method | Path | Purpose | Key request fields | Response shape |
|--------|------|---------|--------------------|----------------|
| `GET` | `/resources` | List resources | Query: `limit`, `offset` | `200` `{ "items": Resource[], "total": number }` |
| `POST` | `/resources` | Create a resource | Body: `name` (required), `description` | `201` `Resource` |
| `GET` | `/resources/{id}` | Fetch a single resource | Path: `id` | `200` `Resource` |
| `PUT` | `/resources/{id}` | Replace a resource | Path: `id`; Body: `name`, `description` | `200` `Resource` |
| `DELETE` | `/resources/{id}` | Delete a resource | Path: `id` | `204` (no body) |

`Resource` object:

```json
{
  "id": "string",
  "name": "string",
  "description": "string | null",
  "created_at": "RFC 3339 timestamp",
  "updated_at": "RFC 3339 timestamp"
}
```

---

## Viewing and regenerating the OpenAPI spec

### View it live

With the server running, open the spec directly:

```bash
curl http://localhost:8080/openapi.json | jq .
```

To browse it interactively, load the URL into any OpenAPI viewer, for example:

- **Swagger UI:** `https://petstore.swagger.io` → paste the URL, or run a local Swagger UI container pointed at `/openapi.json`.
- **Redoc:** `npx @redocly/cli preview-docs http://localhost:8080/openapi.json`
- **Insomnia / Postman:** *Import → From URL* → `http://localhost:8080/openapi.json`.

### Regenerate / export the spec

The spec is generated from the Rust source using [`utoipa`](https://docs.rs/utoipa). The route handlers and their request/response types are annotated with `#[utoipa::path(...)]` and `#[derive(ToSchema)]`, and the document is assembled in the `ApiDoc` struct.

To export the spec to a file (useful for committing it or feeding it to code generators):

```bash
# While the server is running
curl -s http://localhost:8080/openapi.json > openapi.json
```

If the project provides a dedicated export binary or test that writes the spec, run it with:

```bash
cargo run --bin export-openapi > openapi.json
```

> When you add or change an endpoint, update the corresponding `#[utoipa::path]` annotation and the `paths(...)` list in `ApiDoc`, then refresh this document so the summary stays in sync with `/openapi.json`.